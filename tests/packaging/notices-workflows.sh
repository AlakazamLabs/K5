#!/usr/bin/env bash
# The GitHub workflows the third-party notices run in, read without GitHub:
#   - every run: block of the workflows the notices touch parses (bash -n,
#     with each ${{ ... }} expression as a word), so a step spliced into
#     another's if/fi fails here, not on a release tag ("unexpected end of
#     file" on every run);
#   - every release-tag check in them ([[ "$IN_TAG" =~ ... ]], [[ "$TAG"
#     =~ ... ]]) takes a stable tag and a release candidate (vX.Y.Z,
#     vX.Y.Z-rc.N) and refuses anything else.
# No network, no cargo. Run with: bash tests/packaging/notices-workflows.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
# bash 3.2 hands this trap a 0 after a set -u crash: a run that stopped
# before its summary exits 1.
finished=0
trap 'rc=$?; rm -rf "$tmp"; [ "$rc" != 0 ] || [ "$finished" = 1 ] || rc=1; exit $rc' EXIT

# The workflows with a notices step or check (app-linux, arch-package,
# daemon-binaries) and the one that runs the notices tests (checks).
WORKFLOWS=(.github/workflows/app-linux.yml .github/workflows/arch-package.yml
    .github/workflows/daemon-binaries.yml .github/workflows/checks.yml)

# extract <workflow> <out dir>: each run: block to <out dir>/<n>.sh, its
# first line "# <workflow>:<line> <step name>"; prints how many.
extract() {
    python3 -I - "$1" "$2" <<'PY'
import os, re, sys
path, out = sys.argv[1], sys.argv[2]
lines = open(path).read().split("\n")
n, name, i = 0, "", 0
while i < len(lines):
    line = lines[i]
    m = re.match(r"^(\s*)-\s+name:\s*(.*)$", line)
    if m:
        name = m.group(2).strip()
    m = re.match(r"^(\s*)(?:-\s+)?run:\s*(.*)$", line)
    if not m:
        i += 1
        continue
    key_col = len(m.group(1)) + (2 if line.lstrip().startswith("-") else 0)
    val, start = m.group(2).strip(), i + 1
    body = []
    if val in ("|", "|-", "|+", ">", ">-"):
        i += 1
        while i < len(lines) and (not lines[i].strip() or len(lines[i]) - len(lines[i].lstrip()) > key_col):
            body.append(lines[i])
            i += 1
        ind = min((len(b) - len(b.lstrip()) for b in body if b.strip()), default=0)
        body = [b[ind:] for b in body]
    else:
        body = [val]
        i += 1
    # A GitHub expression is a word to bash (the runner puts its value in).
    text = re.sub(r"\$\{\{.*?\}\}", "GHA_EXPR", "\n".join(body))
    n += 1
    with open(os.path.join(out, f"{n:03d}.sh"), "w") as fh:
        fh.write(f"# {path}:{start} {name}\n{text}\n")
print(n)
PY
}

echo "every run: block of the notices' workflows parses (bash -n):"
for wf in "${WORKFLOWS[@]}"; do
    d="$tmp/$(basename "$wf" .yml)"
    mkdir -p "$d"
    n="$(extract "$ROOT/$wf" "$d")"
    bad=""
    for f in "$d"/*.sh; do
        [ -e "$f" ] || continue
        err="$(bash -n "$f" 2>&1)" || bad="$bad
$(head -1 "$f"): $err"
    done
    if [ "$n" -gt 0 ] && [ -z "$bad" ]; then
        pass "$wf: its $n run: blocks parse"
    else
        fail "$wf: a run: block does not parse (or none found: $n)" "$bad"
    fi
done

echo "the extraction and the check catch a step spliced into an if:"
broken="$tmp/broken.yml"
cat > "$broken" <<'EOF'
jobs:
  build:
    steps:
      - name: Only K2
        run: |
          if [ "$X" = 1 ]; then
            exit 1
      - name: Notices
        run: |
          set -euo pipefail
          if [ "$(echo ${{ github.ref_name }})" = generate ]; then
            echo made
          fi
EOF
mkdir -p "$tmp/broken"
n="$(extract "$broken" "$tmp/broken")"
if [ "$n" = 2 ] && ! bash -n "$tmp/broken/001.sh" 2>/dev/null && bash -n "$tmp/broken/002.sh"; then
    pass "an if with no fi is refused; the step after it (with a \${{ }} expression) parses on its own"
else
    fail "broken fixture" "n=$n; $(cat "$tmp"/broken/*.sh)"
fi

echo "every release-tag check takes vX.Y.Z and vX.Y.Z-rc.N, nothing else:"
python3 -I - "$ROOT" "${WORKFLOWS[@]}" > "$tmp/regexes" <<'PY'
import re, sys
root = sys.argv[1]
for wf in sys.argv[2:]:
    for no, line in enumerate(open(f"{root}/{wf}").read().split("\n"), 1):
        m = re.search(r'\[\[ "\$(IN_TAG|TAG)" =~ (\S+) \]\]', line)
        if m:
            print(f"{wf}:{no}\t{m.group(2)}")
PY
nre="$(wc -l < "$tmp/regexes" | tr -d ' ')"
[ "$nre" -ge 6 ] && pass "$nre release-tag checks found (the three notices steps among them)" \
    || fail "release-tag checks found: $nre (want the three notices steps' and the rest)" "$(cat "$tmp/regexes")"
for wf in app-linux.yml arch-package.yml daemon-binaries.yml; do
    grep -q "^.github/workflows/$wf:" "$tmp/regexes" || fail "$wf has no release-tag check to test"
done
good=(v0.47.7 v0.47.7-rc.1 v0.47.7-rc.12 v1.0.0)
junk=(0.47.7 v0.47 v0.47.7-rc.0 v0.47.7-rc. v0.47.7-beta.1 v0.47.7-rc.1x "v0.47.7 x" v0.47.7a main refs/tags/v0.47.7 "")
while IFS=$'\t' read -r where re; do
    bad=""
    for t in "${good[@]}"; do [[ "$t" =~ $re ]] || bad="$bad refused:$t"; done
    for t in "${junk[@]}"; do ! [[ "$t" =~ $re ]] || bad="$bad took:'$t'"; done
    if [ -z "$bad" ]; then
        pass "$where: takes ${good[*]}; refuses the rest"
    else
        fail "$where ($re):$bad"
    fi
done < "$tmp/regexes"

echo ""
finished=1
echo "notices-workflows: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
