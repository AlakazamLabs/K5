#!/usr/bin/env bash
# The tag-push workflows and a release that isn't public yet: they wait for
# the publish, never replace a file that is there, and never touch a signed
# one (scripts/release-tag-files.sh). gh is a stub over a folder per release.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="$ROOT/scripts/release-tag-files.sh"
tmp="$(mktemp -d)"
finished=0
trap 'rc=$?; rm -rf "$tmp"; [ "$rc" != 0 ] || [ "$finished" = 1 ] || rc=1; exit $rc' EXIT
. "$ROOT/tests/packaging/_shasum.sh"; need_shasum "$tmp"
npass=0 nfail=0
pass() { echo "  ok: $1"; npass=$((npass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || echo "        $2" >&2; nfail=$((nfail + 1)); }

# A release is $STUB_REL/<tag>/ (its files) with $STUB_REL/<tag>.draft while
# it is a draft; <file> named in <tag>.broken is a broken upload. Each `view
# isDraft` takes the next line of $STUB_ANSWERS while there is one:
# draft | public | none | down; then it is public, unless STUB_DRAFT=1.
# STUB_NODIGEST=1: GitHub gives no sums. STUB_TAG_AT: the tag's commit, one
# answer a line, the last one stays. STUB_TWICE=1: every file is listed twice.
mkdir -p "$tmp/bin" "$tmp/rel"
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$STUB_LOG"
rel="$STUB_REL/$3"
case "$1 $2 $*" in
    "api repos/stub/K2/commits/"*)
        [ -s "${STUB_TAG_AT:-/dev/null}" ] || exit 1
        head -1 "$STUB_TAG_AT"
        [ "$(wc -l < "$STUB_TAG_AT")" -le 1 ] || sed -i.bak 1d "$STUB_TAG_AT" ;;
    "release view "*"--json isDraft,assets"*)
        # What the script's jq keeps: a published release's whole files.
        [ -d "$rel" ] && [ "${STUB_DRAFT:-0}" != 1 ] || exit 0
        for f in "$rel"/*; do [ ! -e "$f" ] || grep -qxF "$(basename "$f")" "$rel.broken" 2>/dev/null || basename "$f"; done ;;
    "release view "*"--json isDraft"*)
        if [ ! -s "$STUB_ANSWERS" ] && [ -d "$rel" ]; then [ "${STUB_DRAFT:-0}" = 1 ] && echo true || echo false; exit 0; fi
        a="$(head -1 "$STUB_ANSWERS")"; sed -i.bak 1d "$STUB_ANSWERS"
        case "$a" in
            draft) echo true ;;
            public) echo false ;;
            down) echo "HTTP 502" >&2; exit 1 ;;
            *) echo "release not found" >&2; exit 1 ;;
        esac ;;
    "release view "*"--json assets"*)
        [ -d "$rel" ] || { echo "release not found" >&2; exit 1; }
        for f in "$rel"/*; do
            [ -e "$f" ] || continue
            n="$(basename "$f")" st=uploaded d="sha256:$(shasum -a 256 "$f" | awk '{print $1}')"
            if grep -qxF "$n" "$rel.broken" 2>/dev/null; then st=starter; d=-; fi
            [ -z "${STUB_NODIGEST:-}" ] || d=-
            printf '%s\t%s\t%s\n' "$n" "$st" "$d"
            [ "${STUB_TWICE:-0}" != 1 ] || printf '%s\tstarter\t-\n' "$n"
        done ;;
    "release upload "*)
        [ -z "${STUB_UPLOAD_FAIL:-}" ] || { echo "stub: HTTP 408" >&2; exit 1; }
        n="$(basename "$4")"
        case " $* " in *" --clobber "*) ;; *) [ ! -e "$rel/$n" ] || { echo "stub: asset exists" >&2; exit 1; } ;; esac
        cp "$4" "$rel/$n"
        if [ -f "$rel.broken" ]; then grep -vxF "$n" "$rel.broken" > "$rel.b" || true; mv "$rel.b" "$rel.broken"; fi ;;
    "release download "*)
        while [ $# -gt 0 ]; do case "$1" in --pattern) pat="$2"; shift 2 ;; --dir) dir="$2"; shift 2 ;; *) shift ;; esac; done
        cp "$rel/$pat" "$dir/" ;;
    *) echo "stub: unexpected gh $*" >&2; exit 98 ;;
esac
STUB
chmod +x "$tmp/bin/gh"
export PATH="$tmp/bin:$PATH" STUB_REL="$tmp/rel" STUB_LOG="$tmp/gh.log" STUB_ANSWERS="$tmp/answers" K2_RELEASE_REPO=stub/K2 K2_TAG_POLL_SECS=0

# check <name> <want rc> <want text> <args…>
check() {
    local name="$1" want="$2" text="$3" rc=0
    shift 3
    bash "$SCRIPT" "$@" > "$tmp/out" 2>&1 || rc=$?
    if [ "$rc" = "$want" ] && { [ -z "$text" ] || grep -qF -- "$text" "$tmp/out"; }; then pass "$name"
    else fail "$name" "exit $rc (wanted $want), wanted '$text' in: $(cat "$tmp/out")"; fi
}
# is <name> <file> <text>: the file on v1.0.0 holds exactly this.
is() { if [ "$(cat "$tmp/rel/v1.0.0/$2" 2>/dev/null)" = "$3" ]; then pass "$1"; else fail "$1" "$2: $(cat "$tmp/rel/v1.0.0/$2" 2>&1)"; fi; }
uploads() { grep -c '^release upload' "$STUB_LOG" || true; }
fresh() { rm -rf "$tmp/rel/v1.0.0" "$tmp/rel/v1.0.0.broken"; mkdir -p "$tmp/rel/v1.0.0"; : > "$STUB_LOG"; }

echo "== wait-published =="
check "no arguments: exit 2" 2 "Usage:"
check "minutes that are no number: exit 2" 2 "Usage:" wait-published v1.0.0 soon
: > "$STUB_LOG"
printf '%s\n' none draft down draft public > "$STUB_ANSWERS"
check "no release, a draft, a GitHub that is down: it waits on, until public" 0 "v1.0.0 is published." wait-published v1.0.0 5
if [ "$(grep -c isDraft "$STUB_LOG")" = 5 ]; then pass "it asked five times"; else fail "asked" "$(cat "$STUB_LOG")"; fi
printf 'draft\n' > "$STUB_ANSWERS"
check "still a draft at the limit: exit 1, one sentence, and what to do" 1 "v1.0.0 was not published within 0 min; nothing was put on it. Once it is, re-run the failed jobs of this run." wait-published v1.0.0 0
if [ "$(uploads)" = 0 ]; then pass "waiting uploads nothing"; else fail "uploaded while waiting"; fi
check "a tag that is none is refused at once" 2 "::error::not a release tag: v1.0" wait-published v1.0 300
printf 'draft\n' > "$STUB_ANSWERS"
check "minutes with a zero in front" 1 "was not published within 0 min" wait-published v1.0.0 00
A=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa B=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
export STUB_TAG_AT="$tmp/tagat"
printf '%s\n' "$A" "$A" "$B" > "$STUB_TAG_AT"; printf '%s\n' draft draft draft > "$STUB_ANSWERS"
check "the tag moves on while it waits: it ends at once, and says so" 1 "v1.0.0 now points at bbbbbbbbbbbb, this run was for aaaaaaaaaaaa" wait-published v1.0.0 300 "$A"
printf '%s\n' "$B" > "$STUB_TAG_AT"; printf 'public\n' > "$STUB_ANSWERS"
check "published, but for other code: not this run's" 1 "its files are not that release's" wait-published v1.0.0 5 "$A"
printf '%s\n' "$A" > "$STUB_TAG_AT"; printf '%s\n' draft public > "$STUB_ANSWERS"
check "the tag stays: as before" 0 "v1.0.0 is published." wait-published v1.0.0 5 "$A"
: > "$STUB_TAG_AT"; printf '%s\n' draft public > "$STUB_ANSWERS"
check "GitHub doesn't say where the tag is: it waits on" 0 "v1.0.0 is published." wait-published v1.0.0 5 "$A"
: > "$STUB_ANSWERS"

echo "== has-arch-package =="
P=k5-1.0.0-x86_64.pkg.tar.zst
rm -rf "$tmp/rel/v1.0.0"; mkdir -p "$tmp/rel/v1.0.0"
check "no package: 1" 1 "" has-arch-package v1.0.0
echo pkg > "$tmp/rel/v1.0.0/$P"
check "the package without its sums line: 1" 1 "" has-arch-package v1.0.0
printf '%064d  %s\n' 0 "$P" > "$tmp/rel/v1.0.0/SHA256SUMS-linux-x86_64.txt"
check "both: nothing to do" 0 "v1.0.0 has $P and its sums line" has-arch-package v1.0.0
STUB_DRAFT=1 check "both, on a draft: 1" 1 "" has-arch-package v1.0.0
echo "$P" > "$tmp/rel/v1.0.0.broken"
check "a package that broke off: 1" 1 "" has-arch-package v1.0.0
rm -f "$tmp/rel/v1.0.0.broken"

echo "== add =="
f="$tmp/new/k2-node-linux-x86_64"; mkdir -p "$tmp/new"
echo ours > "$f"; echo ours-sum > "$f.sha256"
n="$(basename "$f")"
check "a missing file: exit 1" 1 "is missing or empty" add v1.0.0 "$tmp/new/none"
check "a release that isn't there: exit 1" 1 "release not found" add v0.0.0 "$f"

fresh
STUB_DRAFT=1 check "a draft: nothing is put on it" 1 "v1.0.0 is not published: nothing was put on it" add v1.0.0 "$f"
echo x > "$tmp/rel/v1.0.0/y"
STUB_TWICE=1 check "a list that names a file twice: nothing is put on it" 1 "is on it twice): nothing was uploaded" add v1.0.0 "$f"
if [ "$(uploads)" = 0 ]; then pass "and nothing was sent"; else fail "sent" "$(cat "$STUB_LOG")"; fi

fresh
check "not there: uploaded" 0 "Uploaded $n to v1.0.0." add v1.0.0 "$f"
is "the file is ours" "$n" ours
is "its .sha256 too" "$n.sha256" ours-sum

: > "$STUB_LOG"
check "the same bytes again: left" 0 "already has these exact $n bytes; left as they are" add v1.0.0 "$f"
if [ "$(uploads)" = 0 ]; then pass "nothing was sent again"; else fail "sent again" "$(cat "$STUB_LOG")"; fi

fresh; echo theirs > "$tmp/rel/v1.0.0/$n"; echo theirs-sum > "$tmp/rel/v1.0.0/$n.sha256"; echo sig > "$tmp/rel/v1.0.0/$n.sig"
check "there, signed, other bytes: a warning, exit 0" 0 "::warning::v1.0.0 already has $n and its signature, with other bytes" add v1.0.0 "$f"
is "the signed file stays" "$n" theirs
is "its .sha256 stays" "$n.sha256" theirs-sum
if [ "$(uploads)" = 0 ]; then pass "nothing was sent"; else fail "sent" "$(cat "$STUB_LOG")"; fi

fresh; echo theirs > "$tmp/rel/v1.0.0/$n"
check "there, unsigned, other bytes: left too" 0 "The published file stays" add v1.0.0 "$f"
is "the unsigned file stays" "$n" theirs
if [ ! -e "$tmp/rel/v1.0.0/$n.sha256" ]; then pass "our .sha256 isn't put beside other bytes"; else fail "a wrong .sha256"; fi
check "--same-bytes: other bytes are an error" 1 "::error::v1.0.0 has a DIFFERENT $n" add --same-bytes v1.0.0 "$f"
is "and still nothing is replaced" "$n" theirs

fresh; echo ours > "$tmp/rel/v1.0.0/$n"
check "the same bytes without a .sha256" 0 "Uploaded $n.sha256" add v1.0.0 "$f"
is "the .sha256 was added" "$n.sha256" ours-sum

for s in sig sig2; do
    fresh; echo sig > "$tmp/rel/v1.0.0/$n.$s"
    check "a .$s without its file: exit 1" 1 "::error::v1.0.0 has $n.$s but no complete $n" add v1.0.0 "$f"
    if [ "$(uploads)" = 0 ]; then pass "nothing was put under that .$s"; else fail "sent under a signature"; fi
done

fresh; echo ou > "$tmp/rel/v1.0.0/$n"; echo "$n" > "$tmp/rel/v1.0.0.broken"
check "a broken upload is sent again" 0 "Uploaded $n to v1.0.0." add v1.0.0 "$f"
is "whole now" "$n" ours
fresh; echo ou > "$tmp/rel/v1.0.0/$n"; echo "$n" > "$tmp/rel/v1.0.0.broken"; echo sig > "$tmp/rel/v1.0.0/$n.sig"
check "a broken upload with a signature: exit 1" 1 "but no complete $n" add v1.0.0 "$f"

fresh; echo theirs > "$tmp/rel/v1.0.0/$n"
STUB_NODIGEST=1 check "GitHub gives no sum: the download decides" 0 "The published file stays" add v1.0.0 "$f"
fresh
STUB_UPLOAD_FAIL=1 check "an upload that fails: exit 1" 1 "HTTP 408" add v1.0.0 "$f"
if grep -q "Uploaded" "$tmp/out"; then fail "it said Uploaded" "$(cat "$tmp/out")"; else pass "and it doesn't say Uploaded"; fi
fresh; echo theirs > "$tmp/rel/v1.0.0/$n"; echo b > "$tmp/new/b"
check "one refused file doesn't keep the next one off, and the end is exit 1" 1 "Uploaded b to v1.0.0." add --same-bytes v1.0.0 "$f" "$tmp/new/b"

echo "== the workflows =="
# only <tree>: every way onto the release goes through the scripts, after the wait.
only() {
    python3 -I - "$1/.github/workflows" <<'PY'
import re, sys
d = sys.argv[1]
def jobs(name):
    s = open(d + "/" + name).read()
    body = s[s.index("\njobs:\n") + 6:]
    out = {}
    for j in re.split(r"\n  (?=[a-z][a-z0-9-]*:\n)", body)[1:]:
        k, v = j.split(":\n", 1)
        out[k] = "\n".join(l for l in v.split("\n") if not l.strip().startswith("#"))
    return s, out
for wf in ("daemon-binaries.yml", "arch-package.yml"):
    s, js = jobs(wf)
    code = "\n".join(js.values())
    assert "gh release upload" not in code and "--clobber" not in code, wf + ": uploads past the scripts"
    assert "wait-published" in js["published"] and "self-hosted" not in js["published"], wf + ": the wait"
    assert "contents: read" in js["published"] and "secrets.GITHUB_TOKEN" in js["published"], wf
    # The tools of a job after the wait are this workflow's, not the tag's.
    assert "ref: ${{ github.workflow_sha }}" in js["published"], wf
_, js = jobs("daemon-binaries.yml")
# A tag that is given up must never hold up another tag's run: no wait on our
# machines, and no group that two tags share.
def group(s):
    m = re.search(r"^concurrency:\n  group: (.*)\n  cancel-in-progress: (.*)$", s, re.M)
    assert m, "no concurrency"
    return m.group(1), m.group(2)
for wf in ("daemon-binaries.yml", "arch-package.yml"):
    s, js2 = jobs(wf)
    g, cancel = group(s)
    assert "github.event.inputs.tag" in g and "github.ref_name" in g, wf + ": tags share the group " + g
    assert cancel == "false", wf + ": a run is cut off in the middle of an upload"
    for name, job in js2.items():
        if "self-hosted" in job:
            for m in re.findall(r"wait-published \S+ (\d+)", job):
                assert int(m) <= 5, "%s: %s waits %s min on our machine" % (wf, name, m)
b = js["build-linux-daemon"]
assert "    needs: published" in b and "release-tag-files.sh add" in b, "the build starts after the publish"
i = js["upload-mail-helper-installer"]
assert "    needs: published" in i and i.count("release-tag-files.sh add --same-bytes") == 2, "the installers"
s, js = jobs("arch-package.yml")
b = js["build-arch-pkg"]
assert "arch-upload-pkg.sh" not in b and "wait" not in b.lower(), "the Arch build uploads or waits"
assert "actions/upload-artifact@" in b and "name: arch-package-build" in b and "overwrite: true" in b, "the package is kept"
assert "    needs: needed" in b and "has-arch-package" in js["needed"]
assert "    needs: build-arch-pkg" in js["published"] and "    needs: published" in js["upload"] and "    needs: upload" in js["sums"]
# A job sees the outputs of the jobs it names, no others.
for name, job in js.items():
    need = re.search(r"^    needs: (\S+)$", job, re.M)
    for got in re.findall(r"needs\.([a-z-]+)\.outputs", job):
        assert need and got == need.group(1), "%s reads %s's outputs without needing it" % (name, got)
u = js["upload"]
assert u.index("gh run download") < u.index('[ "$line" = "$SUMS_LINE" ]') < u.index('cmp "$DIR/THIRD-PARTY-NOTICES.txt" "$DIR/package.txt"') < u.index("scripts/arch-upload-pkg.sh"), "the kept package is checked"
assert "      actions: read" in u and "actions: read" not in s.replace(u, "").split("\njobs:\n")[0], "gh run download needs actions: read, and only there"
for j in ("published", "upload"):
    assert "github.event_name == 'push' && github.sha" in js[j] and '${COMMIT:+"$COMMIT"}' in js[j], j + ": the tag may have moved on"
PY
}
if only "$ROOT"; then pass "both workflows wait, then upload through the scripts alone"; else fail "the workflows" "see above"; fi
# The check itself: each of these must be caught.
caught() { # name, workflow, old, new
    rm -rf "$tmp/t"; mkdir -p "$tmp/t/.github"; cp -R "$ROOT/.github/workflows" "$tmp/t/.github/"
    python3 -I - "$tmp/t/.github/workflows/$2" "$3" "$4" <<'PY' || { fail "$1" "the place is gone"; return; }
import sys
p, a, b = sys.argv[1:]
t = open(p).read()
if a not in t: sys.exit(1)
open(p, "w").write(t.replace(a, b))
PY
    if only "$tmp/t" 2>/dev/null; then fail "not caught: $1"; else pass "caught: $1"; fi
}
caught "a --clobber upload" daemon-binaries.yml 'release-tools/scripts/release-tag-files.sh add --same-bytes "$TAG" "$K5_MH" "$K5_RH"' 'gh release upload "$TAG" "$K5_MH" "$K5_RH" --clobber'
caught "jobs that don't wait" daemon-binaries.yml "    needs: published" "    needs: legs"
caught "one group for all tags" daemon-binaries.yml 'group: daemon-binaries-${{ github.event.inputs.tag || github.ref_name }}' 'group: k2-linux-ship'
caught "a wait on our own machine" arch-package.yml 'wait-published "$IN_TAG" 5 ' 'wait-published "$IN_TAG" 150 '
caught "an upload that is cut off by a new run" arch-package.yml 'cancel-in-progress: false' 'cancel-in-progress: true'
caught "an Arch upload that doesn't wait" arch-package.yml "    needs: published" "    needs: build-arch-pkg"
caught "a kept package nobody checks" arch-package.yml '[ "$line" = "$SUMS_LINE" ]' '[ -n "$line" ]'
caught "a package with other notices" arch-package.yml 'cmp "$DIR/THIRD-PARTY-NOTICES.txt" "$DIR/package.txt"' 'true'
caught "outputs of a job that isn't named" arch-package.yml "needs.published.outputs.sums_line" "needs.build-arch-pkg.outputs.sums_line"

echo "== the Arch upload job's own steps =="
# step <name>: that step's run: block.
step() {
    python3 -I - "$ROOT/.github/workflows/arch-package.yml" "$1" <<'PY'
import re, sys, textwrap
s = open(sys.argv[1]).read()
b = s[s.index("- name: " + sys.argv[2] + "\n"):]
print(textwrap.dedent(re.search(r"        run: \|\n((?:          .*\n|\n)+)", b).group(1)))
PY
}
P=k5-1.0.0-x86_64.pkg.tar.zst
mkdir -p "$tmp/x/usr/share/licenses/k5" "$tmp/kept" "$tmp/gh2"
echo "the list" > "$tmp/x/usr/share/licenses/k5/THIRD-PARTY-NOTICES.txt"
tar -C "$tmp/x" -cf "$tmp/kept/$P" usr
cat > "$tmp/gh2/gh" <<'STUB'
#!/usr/bin/env bash
while [ $# -gt 0 ]; do case "$1" in --dir) dir="$2"; shift 2 ;; run) from="$KEPT"; shift ;; release) from="$PUB"; shift ;; *) shift ;; esac; done
cp "$from"/* "$dir/"
STUB
chmod +x "$tmp/gh2/gh"
line="$(bash "$ROOT/scripts/linux-sums.sh" line "$tmp/kept/$P")"
runstep() { # <step> [NAME=value…]
    local n="$1"; shift
    step "$n" > "$tmp/step.sh"; : > "$tmp/env"; : > "$tmp/output"
    (cd "$ROOT" && env PATH="$tmp/gh2:$PATH" KEPT="$tmp/kept" PUB="$tmp/pub" RUNNER_TEMP="$tmp" GITHUB_ENV="$tmp/env" GITHUB_OUTPUT="$tmp/output" \
        REPO=stub/K2 RUN_ID=7 IN_TAG=v1.0.0 "$@" bash "$tmp/step.sh") > "$tmp/out" 2>&1
}
if runstep "The package this run built" SUMS_LINE="$line" && grep -qx "line=$line" "$tmp/output"; then pass "the kept package is taken by its sums line"
else fail "the kept package" "$(cat "$tmp/out")"; fi
pkg="$(sed -n 's/^PKG_PATH=//p' "$tmp/env")"
if ! runstep "The package this run built" SUMS_LINE="$(printf '%064d' 0)  $P" && grep -q "is not the one the build job made" "$tmp/out"; then pass "another package is refused"
else fail "another package" "$(cat "$tmp/out")"; fi
mkdir -p "$tmp/pub"; echo "the list" > "$tmp/pub/THIRD-PARTY-NOTICES.txt"
if runstep "The package holds the release's third-party notices" PKG_PATH="$pkg"; then pass "the release's notices in the package: goes on"
else fail "same notices" "$(cat "$tmp/out")"; fi
echo "another list" > "$tmp/pub/THIRD-PARTY-NOTICES.txt"
if ! runstep "The package holds the release's third-party notices" PKG_PATH="$pkg" && grep -q "are not v1.0.0's; it was not uploaded" "$tmp/out"; then pass "other notices: refused"
else fail "other notices" "$(cat "$tmp/out")"; fi

echo ""
finished=1
echo "release-tag-files: $npass passed, $nfail failed"
[ "$nfail" -eq 0 ]
