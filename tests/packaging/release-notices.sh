#!/usr/bin/env bash
# release.sh's third-party notices where a run doesn't make them at Step 1.7,
# on stand-ins (no cargo, no network, no build):
#   - k2_notices_resume (a resumed run, K2_RELEASE_RESUME=5|6|7|7.5|8): the
#     first run's list, by the sha256 that run recorded, goes where the
#     builds embed it, with K2_NOTICES_REQUIRE_LIST=1 and the list's
#     variables; no list, no recorded sha256 or other bytes: it stops, and
#     the placeholder stays; feed mode makes the compute builds' input too;
#   - Step 8.65 (K2_WEB_MANIFEST_K5=1) gives k2wm_build the release's list
#     (K2_NOTICES_LIST, exported), also when Step 8.6 was skipped
#     (K2_SKIP_WEB_PUBLISH=1);
#   - k2wm_build (scripts/lib/web-manifest.sh) checks the web build's
#     notices page (check-third-party-notices.sh --web-out) and stops,
#     with no manifest, when it is not the release's list.
#   - k2_notices_generate (Step 1.7, called under ||, where set -e is off):
#     a failed step stops it there; nothing after it runs (a refused
#     cargo-about is never run), and a list an earlier run left is gone;
#   - the EXIT trap: a placeholder not put back fails the run (exit 1),
#     with its warning, where the run would have passed;
#   - Step 1.7: the list is made in the bump, before the early Windows and
#     Intel builds; feed mode's draft comes only after the approval; an
#     early build's bytes are the bytes that ship, and a list that changed
#     stops the release at Step 8.57.
# Run with: bash tests/packaging/release-notices.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"
# bash 3.2 hands this trap a 0 after a set -u crash: a run that stopped
# before its summary exits 1.
finished=0
trap 'rc=$?; rm -rf "$tmp"; [ "$rc" != 0 ] || [ "$finished" = 1 ] || rc=1; exit $rc' EXIT

# fn <name>: release.sh's function <name>, as written.
fn() {
    python3 -I - "$REL" "$1" <<'PY'
import re, sys
s = open(sys.argv[1]).read()
m = re.search(r"^" + re.escape(sys.argv[2]) + r"\(\) \{\n.*?^\}\n", s, re.S | re.M)
if not m:
    sys.exit(f"release.sh has no {sys.argv[2]}()")
print(m.group(0))
PY
}
fn k2_notices_resume > "$tmp/resume.sh" || fail "release.sh defines k2_notices_resume (a resumed run's notices)"
fn k2_notices_compute_input > "$tmp/input.sh"

echo "k2_notices_resume: a resumed run takes the first run's list:"
# A project with the list Step 1.7 left (target/notices) and a stand-in
# third-party-notices.sh: use checks the sha256 and copies, as the real one.
P="$tmp/proj"
mkdir -p "$P/scripts/notices" "$P/resources" "$P/target/notices"
cat > "$P/scripts/notices/third-party-notices.sh" <<'EOF'
#!/usr/bin/env bash
echo "notices $*" >> "$T_LOG"
case "$1" in
    use) got="$(shasum -a 256 "$2" | cut -d' ' -f1)"
         [ "$got" = "$3" ] || { echo "third-party-notices: $2 has sha256 $got, the release's list is $3" >&2; exit 1; }
         cp "$2" "$(dirname "$0")/../../resources/third-party-notices.txt" ;;
    check-list) grep -q '^THIRD-PARTY NOTICES$' "$2" ;;
    *) exit 2 ;;
esac
EOF
printf 'THIRD-PARTY NOTICES\n\nthe first run'"'"'s list\n' > "$P/target/notices/THIRD-PARTY-NOTICES.txt"
SUM="$(shasum -a 256 "$P/target/notices/THIRD-PARTY-NOTICES.txt" | cut -d' ' -f1)"
reset_proj() {
    printf 'THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated\n' > "$P/resources/third-party-notices.txt"
    printf '%s' "$SUM" > "$P/target/notices/recorded-0.47.7.sha256"
    printf 'THIRD-PARTY NOTICES\n\nthe first run'"'"'s list\n' > "$P/target/notices/THIRD-PARTY-NOTICES.txt"
    rm -rf "$P/target/notices/THIRD-PARTY-NOTICES.txt.sha256" "$P/.worktrees"
    : > "$tmp/log"
}
# resume [VAR=value...]: k2_notices_resume as release.sh runs it (set -euo
# pipefail, || exit 1); prints the variables it leaves.
resume() {
    (
        cd "$P"
        env T_LOG="$tmp/log" PROJECT_DIR="$P" VERSION=0.47.7 K2_RELEASE_RESUME=6 K2_NOTICES_MODE=generate "$@" bash -c '
            set -euo pipefail
            K2_NOTICES_LIST="$PROJECT_DIR/target/notices/THIRD-PARTY-NOTICES.txt"
            K2_NOTICES_WRITTEN=0
            K2_NOTICES_WITH_DIR=".worktrees/k2-notices-input"
            source "$1"; source "$2"
            k2_notices_resume || exit 1
            echo "WRITTEN=$K2_NOTICES_WRITTEN"
            env | grep -E "^K2_(THIRD_PARTY_NOTICES|THIRD_PARTY_NOTICES_SHA256|NOTICES_REQUIRE_LIST|NOTICES_WITH|NOTICES_JOB_PATH)=" | sort
        ' _ "$tmp/resume.sh" "$tmp/input.sh"
    ) > "$tmp/out" 2>&1
}
reset_proj
if resume && cmp -s "$P/target/notices/THIRD-PARTY-NOTICES.txt" "$P/resources/third-party-notices.txt" \
    && grep -qx "K2_THIRD_PARTY_NOTICES=$P/target/notices/THIRD-PARTY-NOTICES.txt" "$tmp/out" \
    && grep -qx "K2_THIRD_PARTY_NOTICES_SHA256=$SUM" "$tmp/out" && grep -qx "K2_NOTICES_REQUIRE_LIST=1" "$tmp/out" \
    && grep -qx "WRITTEN=1" "$tmp/out" && ! grep -q "^K2_NOTICES_WITH=" "$tmp/out" \
    && [ "$(cut -d' ' -f1 "$P/target/notices/THIRD-PARTY-NOTICES.txt.sha256")" = "$SUM" ] \
    && grep -qx "notices use $P/target/notices/THIRD-PARTY-NOTICES.txt $SUM" "$tmp/log" \
    && grep -qx "notices check-list $P/target/notices/THIRD-PARTY-NOTICES.txt" "$tmp/log"; then
    pass "the first run's list, by its recorded sha256, is where the builds embed it; required (K2_NOTICES_REQUIRE_LIST=1), exported, checked as the one notices file; the placeholder comes back on exit (WRITTEN=1)"
else
    fail "resume with the first run's list" "$(cat "$tmp/out"); log: $(cat "$tmp/log")"
fi
reset_proj
if resume K2_NOTICES_MODE=feed && grep -q "^K2_NOTICES_WITH=.worktrees/k2-notices-input@[0-9a-f]\{40\}$" "$tmp/out" \
    && grep -qx "K2_NOTICES_JOB_PATH=.worktrees/k2-notices-input/THIRD-PARTY-NOTICES.txt" "$tmp/out" \
    && cmp -s "$P/target/notices/THIRD-PARTY-NOTICES.txt" "$P/.worktrees/k2-notices-input/THIRD-PARTY-NOTICES.txt"; then
    pass "feed mode: the compute builds' input (--with) is made from it too"
else
    fail "resume feed" "$(cat "$tmp/out")"
fi
refused() { # <label> <what it says>: the resumed run stops; the placeholder stays
    if ! resume && grep -q "$2" "$tmp/out" && grep -q PLACEHOLDER "$P/resources/third-party-notices.txt" && ! grep -q '^K2_' "$tmp/out"; then
        pass "$1: the resumed run stops, the placeholder stays"
    else
        fail "$1" "$(cat "$tmp/out")"
    fi
}
reset_proj; rm -f "$P/target/notices/THIRD-PARTY-NOTICES.txt"
refused "no list from the first run" "the first run's third-party notices for 0.47.7 are not here"
reset_proj; rm -f "$P/target/notices/recorded-0.47.7.sha256"
refused "no sha256 recorded for this version" "the first run's third-party notices for 0.47.7 are not here"
reset_proj; printf 'THIRD-PARTY NOTICES\n\nother bytes\n' > "$P/target/notices/THIRD-PARTY-NOTICES.txt"
refused "a list that is not the bytes the first run recorded" "is not the list the first run made"

echo "Step 8.65 gives the K5 web bundle the release's list:"
# Step 8.65 as written, with a stand-in web-manifest.sh whose k2wm_build
# says what a program it runs sees in K2_NOTICES_LIST (exported or not).
python3 -I - "$REL" "$tmp/s865.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
i = s.index("# ── Step 8.65: K5 web bundle")
j = s.index("# ── Step 9a (pre-sign)", i)
open(sys.argv[2], "w").write(s[i:j])
PY
W="$tmp/w865"
mkdir -p "$W/scripts/lib"
cat > "$W/scripts/lib/web-manifest.sh" <<'EOF'
k2wm_build() { echo "k2wm_build $* list=$(bash -c 'echo "${K2_NOTICES_LIST:-unset}"')"; mkdir -p "$3"; }
EOF
for skip in 0 1; do
    rc=0; out="$(cd "$W" && env PROJECT_DIR="$W" VERSION=0.47.7 K2_WEB_MANIFEST_K5=1 K2_SKIP_WEB_PUBLISH="$skip" bash -c '
        set -euo pipefail
        K2_NOTICES_LIST="$PROJECT_DIR/target/notices/THIRD-PARTY-NOTICES.txt"
        k2dry_step() { :; }; _rt_step() { :; }; k2_release_pin_sha256() { echo "pin $1"; }
        source "$1"' _ "$tmp/s865.sh" 2>&1)" || rc=$?
    if [ "$rc" = 0 ] && grep -qx "k2wm_build k5 0.47.7 $W/out/web-bundles/k5 list=$W/target/notices/THIRD-PARTY-NOTICES.txt" <<<"$out"; then
        pass "K2_SKIP_WEB_PUBLISH=$skip: Step 8.65 exports K2_NOTICES_LIST itself (not Step 8.6's export): k2wm_build's web build sees the release's list, not the tree's placeholder"
    else
        fail "Step 8.65 K2_SKIP_WEB_PUBLISH=$skip" "rc=$rc $out"
    fi
done

echo "k2wm_build checks the web build's notices page:"
# A checkout with the real web-manifest.sh and stand-ins for what it runs:
# bun (the web build), web-bundle-manifest.py, check-third-party-notices.sh
# (passes unless T_CHECK_FAIL=1; logs its arguments and K2_NOTICES_LIST).
C="$tmp/wm"
mkdir -p "$C/scripts/lib" "$C/brand/k5" "$C/src/renderer/lib" "$C/bin"
cp "$ROOT/scripts/lib/web-manifest.sh" "$C/scripts/lib/"
printf 'id = "k5"\n' > "$C/brand/k5/brand.toml"
printf 'export const BRAND = "k2"\n' > "$C/src/renderer/lib/brand.generated.ts"
cat > "$C/scripts/web-bundle-manifest.py" <<'EOF'
import json, sys
if sys.argv[1] == "serial":
    print(47007)
elif sys.argv[1] == "make":
    print(json.dumps({"files": []}))
EOF
printf 'process.exit(0)\n' > "$C/scripts/brand-values.mjs"
cat > "$C/scripts/check-third-party-notices.sh" <<'EOF'
#!/usr/bin/env bash
echo "check $* list=${K2_NOTICES_LIST:-unset}" >> "$T_LOG"
[ "${T_CHECK_FAIL:-0}" = 0 ] || { echo "notices/index.html says the notices were not generated (the placeholder)" >&2; exit 1; }
EOF
cat > "$C/bin/bun" <<'EOF'
#!/usr/bin/env bash
out=""
while [ $# -gt 0 ]; do [ "$1" = --outDir ] && out="$2"; shift; done
mkdir -p "$out/notices" && echo '<html></html>' > "$out/index.html"
EOF
chmod +x "$C/bin/bun"
wm() { # [VAR=value...]: k2wm_build k5 0.47.7 <out>; sets WRC
    rm -rf "$C/out"; : > "$tmp/wlog"; WRC=0
    (cd "$C" && env PATH="$C/bin:$PATH" T_LOG="$tmp/wlog" K2_NOTICES_LIST="$tmp/list.txt" "$@" \
        bash -c 'source scripts/lib/web-manifest.sh; k2wm_build k5 0.47.7 "$PWD/out"') > "$tmp/wout" 2>&1 || WRC=$?
}
wm
if [ "$WRC" = 0 ] && grep -qx "check --web-out $C/out/tree/app/0.47.7 list=$tmp/list.txt" "$tmp/wlog" && [ -s "$C/out/manifest.json" ]; then
    pass "the web build's notices page is checked (--web-out, against K2_NOTICES_LIST) before the manifest is made"
else
    fail "k2wm_build check" "rc=$WRC $(cat "$tmp/wout"); log: $(cat "$tmp/wlog")"
fi
wm T_CHECK_FAIL=1
if [ "$WRC" != 0 ] && grep -q "notices page is not the release's list" "$tmp/wout" && [ ! -e "$C/out/manifest.json" ] \
    && cmp -s "$C/src/renderer/lib/brand.generated.ts" <(printf 'export const BRAND = "k2"\n'); then
    pass "a page that is not the release's list (the placeholder): k2wm_build stops, no manifest to sign"
else
    fail "k2wm_build placeholder page" "rc=$WRC $(cat "$tmp/wout")"
fi

echo "k2_notices_generate: a failed step stops Step 1.7 there:"
fn k2_notices_generate > "$tmp/gen.sh"
G="$tmp/gproj"
mkdir -p "$G/scripts/notices" "$G/resources" "$G/target/notices"
cat > "$G/scripts/notices/third-party-notices.sh" <<'EOF'
#!/usr/bin/env bash
echo "$1" >> "$T_LOG"
[ "$1" != "${T_FAIL:-}" ] || { echo "third-party-notices: $1 refused (stand-in)" >&2; exit 1; }
case "$1" in
    generate) out=""; while [ $# -gt 0 ]; do [ "$1" = --out ] && out="$2"; shift; done
              printf 'THIRD-PARTY NOTICES\n\nmade now\n' > "$out" ;;
    use) cp "$2" "$(dirname "$0")/../../resources/third-party-notices.txt" ;;
esac
EOF
step17() { # [T_FAIL=<verb>]: Step 1.7's call as written, then a later step; sets SRC
    : > "$tmp/glog"; rm -f "$G/target/notices/recorded-0.47.7.sha256"
    # A valid list an earlier run left: it must not stand in for this one.
    printf 'THIRD-PARTY NOTICES\n\nan earlier run\n' > "$G/target/notices/THIRD-PARTY-NOTICES.txt"
    printf 'placeholder\n' > "$G/resources/third-party-notices.txt"
    SRC=0
    (cd "$G" && env T_LOG="$tmp/glog" PROJECT_DIR="$G" VERSION=0.47.7 "$@" bash -c '
        set -euo pipefail
        K2_NOTICES_LIST="$PROJECT_DIR/target/notices/THIRD-PARTY-NOTICES.txt"
        K2_NOTICES_WRITTEN=0
        source "$1"
        k2_notices_generate || exit 1
        echo "LATER STEP (require-list=${K2_NOTICES_REQUIRE_LIST:-unset})"' _ "$tmp/gen.sh") > "$tmp/gout" 2>&1 || SRC=$?
}
step17
if [ "$SRC" = 0 ] && [ "$(tr '\n' ' ' < "$tmp/glog")" = "features-check install npm-modules generate use " ] \
    && grep -qx "LATER STEP (require-list=1)" "$tmp/gout" && grep -q "made now" "$G/resources/third-party-notices.txt"; then
    pass "every step passes: the list made now goes on, required"
else
    fail "step 1.7 passing" "rc=$SRC $(cat "$tmp/gout"); log: $(tr '\n' ' ' < "$tmp/glog")"
fi
want=""
for v in features-check install npm-modules generate use; do
    want="$want$v "
    step17 T_FAIL="$v"
    if [ "$SRC" != 0 ] && [ "$(tr '\n' ' ' < "$tmp/glog")" = "$want" ] && ! grep -q "LATER STEP" "$tmp/gout" \
        && ! grep -q "an earlier run" "$G/target/notices/THIRD-PARTY-NOTICES.txt" "$G/resources/third-party-notices.txt" 2>/dev/null; then
        pass "$v fails: Step 1.7 stops there (nothing after it runs, no later step; the earlier run's list is not used)"
    else
        fail "step 1.7 with $v failing" "rc=$SRC $(cat "$tmp/gout"); log: $(tr '\n' ' ' < "$tmp/glog")"
    fi
done

echo "the EXIT trap: a placeholder not put back fails the run:"
fn k2_notices_restore > "$tmp/restore.sh"
fn k2_arch_gate_on_exit > "$tmp/onexit.sh"
# Every other function the trap calls is a stand-in that passes.
python3 -I - "$tmp/onexit.sh" > "$tmp/onexit-stubs.sh" <<'PY'
import re, sys
body = open(sys.argv[1]).read().split("\n", 1)[1]
names = set(re.findall(r"^\s*([a-z_][a-z0-9_]*)\b", body, re.M)) | set(re.findall(r"\bif !? ?([a-z_][a-z0-9_]*)", body))
skip = {"local", "trap", "if", "then", "fi", "exit", "echo", "else", "k2_notices_restore"}
for n in sorted(names - skip):
    print(f"{n}() {{ :; }}")
PY
R="$tmp/rproj"
mkdir -p "$R/scripts/notices" "$R/resources"
printf 'import os, sys\nif os.environ.get("T_PH_FAIL") == "1":\n    sys.exit("notices.py: cannot write (stand-in)")\nprint("THIRD-PARTY-NOTICES-PLACEHOLDER:not-generated")\n' > "$R/scripts/notices/notices.py"
printf '#!/usr/bin/env bash\ngrep -q PLACEHOLDER "$(dirname "$0")/../../resources/third-party-notices.txt"\n' > "$R/scripts/notices/third-party-notices.sh"
onexit() { # <the run's own exit> [VAR=value...]: sets ORC
    local own="$1"; shift
    printf 'THIRD-PARTY NOTICES\n\nthe list\n' > "$R/resources/third-party-notices.txt"
    ORC=0
    (cd "$R" && env PROJECT_DIR="$R" "$@" bash -c '
        set -euo pipefail
        K2_NOTICES_WRITTEN=1
        source "$1"; source "$2"; source "$3"
        trap k2_arch_gate_on_exit EXIT
        exit "$4"' _ "$tmp/onexit-stubs.sh" "$tmp/restore.sh" "$tmp/onexit.sh" "$own") > "$tmp/oout" 2>&1 || ORC=$?
}
onexit 0
if [ "$ORC" = 0 ] && grep -q PLACEHOLDER "$R/resources/third-party-notices.txt" && ! grep -q WARNING "$tmp/oout"; then
    pass "a passing run puts the placeholder back and still exits 0"
else
    fail "trap restore ok" "rc=$ORC $(cat "$tmp/oout")"
fi
onexit 0 T_PH_FAIL=1
if [ "$ORC" = 1 ] && grep -q "WARNING: the third-party notices placeholder was not put back" "$tmp/oout"; then
    pass "the placeholder not put back: the warning, and the run that would have passed exits 1"
else
    fail "trap restore failing" "rc=$ORC $(cat "$tmp/oout")"
fi
onexit 7 T_PH_FAIL=1
if [ "$ORC" = 7 ] && grep -q "WARNING: the third-party notices placeholder was not put back" "$tmp/oout"; then
    pass "a run that failed already keeps its own exit status (7), with the warning"
else
    fail "trap restore failing on a failed run" "rc=$ORC $(cat "$tmp/oout")"
fi

echo "Step 1.7 before the early builds; the draft only after the approval (K2's option 1):"
# By the text: Step 1.7 is the bump's last step, the early block bumps
# before it starts Windows and Intel, and the draft is made only by
# k2_notices_after_approval, after the approval or once it is given.
python3 -I - "$REL" > "$tmp/order" 2>&1 <<'PY' || true
import re, sys
s = open(sys.argv[1]).read()
def body(name):
    m = re.search(r"^" + re.escape(name) + r"\(\) \{\n.*?^\}\n", s, re.S | re.M)
    return m.group(0) if m else ""
bump = body("k2_release_bump_version")
ok = []
ok.append(("the bump ends with Step 1.7", bump.rstrip().endswith("k2_release_notices_list\n}") and bump.index("Step 1.5") < bump.index("k2_release_notices_list")))
early = s[s.index("# ── Steps 1, 1.5 and 1.6b"):]
early = early[:early.index("\nfi\n")]
ok.append(("the early block bumps (and so makes the list) before Windows and Intel start",
           early.index("k2_release_bump_version") < early.index("k2_windows_bg_start") < early.index("k2_intel_compute_start")))
drafts = [m.start() for m in re.finditer(r"^\s*k2_notices_draft\b(?!\(\))", s, re.M)]
after = body("k2_notices_after_approval")
ok.append(("k2_notices_draft is called from k2_notices_after_approval alone", len(drafts) == 1 and "k2_notices_draft" in after and s.index(after) < drafts[0] < s.index(after) + len(after)))
approval = s.index("K2_SIGN_APPROVAL_DONE=1\nfi\n")
calls = [m.start() for m in re.finditer(r"^\s*k2_notices_after_approval \|\| exit 1", s, re.M)]
lst = body("k2_release_notices_list")
ok.append(("the after-approval draft runs after the approval, or in Step 1.7 only once it is given",
           len(calls) == 2 and any(c > approval for c in calls) and 'if [ "${K2_SIGN_APPROVAL_DONE:-0}" = 1 ]; then\n    k2_notices_after_approval' in lst))
n857 = s.index("k2dry_step 8.57")
ok.append(("Step 8.57 checks the early bytes before anything ships", s.index("k2_notices_check_early || exit 1", n857) < s.index("release-check", n857)))
for name, good in ok:
    print(("ok " if good else "BAD ") + name)
PY
while IFS= read -r line; do
    case "$line" in
        "ok "*) pass "${line#ok }" ;;
        *) fail "Step 1.7's order" "$line" ;;
    esac
done < "$tmp/order"

# By running them: Step 1.7 with stand-ins; an early build takes the list
# as the Windows build does (K2_THIRD_PARTY_NOTICES, by its sha256); then
# the approval, the draft, and Step 8.57's check of the final bytes.
fn k2_release_notices_list > "$tmp/list17.sh"
fn k2_notices_after_approval > "$tmp/after.sh"
fn k2_notices_check_early > "$tmp/early.sh"
E="$tmp/early"
mkdir -p "$E/target/notices"
early17() { # <K2_NOTICES_MODE> <K2_SIGN_APPROVAL_DONE at Step 1.7> <change the list before 8.57: 0|1>
    (
        cd "$E"
        rm -rf "$E/target/notices"/* "$E/early-build.txt"; : > "$tmp/elog"
        env T_LOG="$tmp/elog" PROJECT_DIR="$E" MODE="$1" APPROVED="$2" CHANGE="$3" bash -c '
            set -euo pipefail
            K2_NOTICES_LIST="$PROJECT_DIR/target/notices/THIRD-PARTY-NOTICES.txt"
            K2_NOTICES_MODE="$MODE"; K2_SIGN_APPROVAL_DONE="$APPROVED"; TAG=v0.47.7; RELEASE_REPO=example/app
            k2dry_step() { :; }; _rt_step() { :; }; k2dry_on() { return 1; }; k2dry_would() { echo "would $*" >> "$T_LOG"; }
            k2_notices_generate() {
                printf "THIRD-PARTY NOTICES\n\nthis run\n" > "$K2_NOTICES_LIST"
                K2_THIRD_PARTY_NOTICES_SHA256="$(shasum -a 256 "$K2_NOTICES_LIST" | cut -d" " -f1)"
                export K2_THIRD_PARTY_NOTICES="$K2_NOTICES_LIST" K2_THIRD_PARTY_NOTICES_SHA256
                echo generate >> "$T_LOG"
            }
            k2_notices_compute_input() { echo compute-input >> "$T_LOG"; }
            k2_notices_draft() { echo "draft approved=$K2_SIGN_APPROVAL_DONE" >> "$T_LOG"; }
            mkdir -p scripts/notices
            printf "#!/usr/bin/env bash\necho \"check-list \$2\" >> \"\$T_LOG\"\n" > scripts/notices/third-party-notices.sh
            source "$1"; source "$2"; source "$3"
            k2_release_notices_list
            # Step 1.6b: the Windows build takes the list by its sha256.
            [ "$(shasum -a 256 "$K2_THIRD_PARTY_NOTICES" | cut -d" " -f1)" = "$K2_THIRD_PARTY_NOTICES_SHA256" ]
            cp "$K2_THIRD_PARTY_NOTICES" early-build.txt
            echo early-build >> "$T_LOG"
            # Step 1.55, then the draft right after it.
            if [ "$K2_SIGN_APPROVAL_DONE" != 1 ]; then
                K2_SIGN_APPROVAL_DONE=1; echo approval >> "$T_LOG"
                k2_notices_after_approval || exit 1
            fi
            # Step 8.57: the bytes beside the release.
            if [ "$CHANGE" = 1 ]; then printf "THIRD-PARTY NOTICES\n\nother bytes\n" > "$K2_NOTICES_LIST"; fi
            k2_notices_check_early || exit 1
            echo shipped >> "$T_LOG"
        ' _ "$tmp/list17.sh" "$tmp/after.sh" "$tmp/early.sh"
    ) > "$tmp/eout" 2>&1
}
if early17 feed 0 0 && [ "$(tr '\n' ' ' < "$tmp/elog")" = "generate check-list $E/target/notices/THIRD-PARTY-NOTICES.txt compute-input early-build approval draft approved=1 shipped " ] \
    && cmp -s "$E/early-build.txt" "$E/target/notices/THIRD-PARTY-NOTICES.txt"; then
    pass "feed, early: the list and the compute input before the early build, the draft only after the approval; the early build's bytes are the bytes that ship"
else
    fail "feed, early" "$(cat "$tmp/eout"); log: $(tr '\n' ' ' < "$tmp/elog")"
fi
if early17 generate 0 0 && [ "$(tr '\n' ' ' < "$tmp/elog")" = "generate check-list $E/target/notices/THIRD-PARTY-NOTICES.txt early-build approval shipped " ]; then
    pass "generate, early: no compute input and no draft"
else
    fail "generate, early" "$(cat "$tmp/eout"); log: $(tr '\n' ' ' < "$tmp/elog")"
fi
if early17 feed 1 0 && [ "$(tr '\n' ' ' < "$tmp/elog")" = "generate check-list $E/target/notices/THIRD-PARTY-NOTICES.txt compute-input draft approved=1 early-build shipped " ]; then
    pass "feed, after Step 0.6 (the approval given): the draft right after the list"
else
    fail "feed, after the approval" "$(cat "$tmp/eout"); log: $(tr '\n' ' ' < "$tmp/elog")"
fi
if ! early17 feed 0 1 && grep -q "FATAL: the third-party notices are not the bytes the builds took at Step 1.7" "$tmp/eout" \
    && ! grep -q shipped "$tmp/elog"; then
    pass "a list that changed after the early builds took it: the release stops at Step 8.57"
else
    fail "changed list" "$(cat "$tmp/eout"); log: $(tr '\n' ' ' < "$tmp/elog")"
fi
# The draft is refused before the approval, whoever calls it.
if ! (env K2_NOTICES_MODE=feed K2_SIGN_APPROVAL_DONE=0 bash -c 'set -euo pipefail; k2dry_on() { return 1; }; k2_notices_draft() { echo DRAFT; }; source "$1"; k2_notices_after_approval || exit 1' _ "$tmp/after.sh" > "$tmp/aout" 2>&1) \
    && grep -q "FATAL: Step 1.7's draft release before the signing approval" "$tmp/aout" && ! grep -q DRAFT "$tmp/aout"; then
    pass "the draft before the approval is refused"
else
    fail "draft before approval" "$(cat "$tmp/aout")"
fi

echo ""
finished=1
echo "release-notices: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
