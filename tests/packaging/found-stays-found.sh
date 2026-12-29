#!/usr/bin/env bash
# "Found" stays found in the scripts that sign or release.
#
# `writer | grep -q X` under pipefail can say "not found" of a text that has
# X: grep stops at its first match, the writer dies of SIGPIPE, and the
# pipe's code is the writer's. Where "not found" stops the run, that is only
# a false alarm. Where "not found" lets the run go on, it is a hole:
#   if writer | grep -q <a thing that must not be there>; then stop; fi
# Such a text is read first: grep -q X <<<"$text" (bash 3.2 has it).
#
# 1. Lint: every `| grep -q` in those scripts is either followed by its own
#    stop (|| die, || return 1, || exit, || fail, || missing=…) or stands in
#    CLOSED below with the reason it can't let anything through. An entry
#    that matches nothing any more fails too.
# 2. Two of the mended places against a long text with the match in its first
#    line, where the old form said "not there" every time.
#
# scripts/k2sign has its own owners and tests; it isn't read here.
# Run with: bash tests/packaging/found-stays-found.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
fail=0
python3 -I - "$PWD" <<'PY' || fail=1
import glob, os, re, sys
root = sys.argv[1]
FILES = ["scripts/release*.sh", "scripts/sign-*.sh", "scripts/*-feed.sh", "scripts/k2-successor.sh", "scripts/linux-sums.sh",
         "scripts/publish-web-bundles.sh", "scripts/windows-nsis-build.sh", "scripts/daemon-manifest.sh", "scripts/macos-*-helper-app.sh",
         "scripts/check-third-party-notices.sh", "scripts/lib/*.sh", "scripts/notices/*.sh", "scripts/brand/*.sh",
         "scripts/ci/build-*.sh", "scripts/ci/cargo-deny.sh", "scripts/ci/repro-build-env.sh"]
ONE = "one line, written at once: the writer is done before grep can stop"
# "file|a piece of the line|why not found lets nothing through", for one place
# or as many as its end says.
CLOSED = [
    "scripts/brand/check-no-placeholder-key.sh|grep -aF -q -f - \"$bin\"|grep reads all of its patterns from the pipe before it looks",
    "scripts/brand/check-update-output.sh|! head -n 1 \"$S/$label.out\"|not found stops",
    "scripts/ci/build-macos-intel-unsigned.sh|! rustup target list|not found adds it again",
    "scripts/ci/cargo-deny.sh|--version|not found installs the pinned one again",
    "scripts/ci/repro-build-env.sh|! printf '%s' \"$K2_NODE_BUILD_COMMIT\"|not found stops",
    "scripts/k2-feed.sh|'404|Not Found'|not found is an error of the check, said and counted (2 places)",
    "scripts/k5-feed.sh|if printf '%s\\n' \"$v\"|" + ONE,
    "scripts/k5-feed.sh|&& printf '%s\\n' \"$VERSION\"|" + ONE,
    "scripts/lib/linux-switch-parts-check.sh|K2_CLI_VERSION=|not found is a missing part: it stops",
    "scripts/lib/release-names.sh|! printf '%s' \"$BRAND_BUNDLE_ID\"|not found stops",
    "scripts/lib/rust-pin.sh|! rustup toolchain list|not found installs the pinned one again",
    "scripts/lib/windows-sign-broker.sh|! printf '%s\\n' \"$req\"|not found refuses the request",
    "scripts/linux-sums.sh|--jq '.assets[].name'|not found waits and asks again",
    "scripts/linux-sums.sh|! cut -f1 \"$listing\" | grep -qxF \"$name\"|not found is a missing file: the check fails",
    "scripts/linux-sums.sh|! cut -f1 \"$listing\" | grep -qxF \"$SUMS_NAME\"|not found is a missing file: the check fails",
    "scripts/publish-web-bundles.sh|! printf '%s' \"$ver\"|" + ONE,
    "scripts/release-promote.sh|if printf '%s\\n' \"$VERSION\"|" + ONE,
    "scripts/release-promote.sh|has_asset() {|each caller stops on not found",
    "scripts/release-promote.sh|printf ' %s ' $group|" + ONE,
    "scripts/release-promote.sh|printf ' %s ' $NOT_GREEN | grep -Eq|" + ONE,
    "scripts/release-promote.sh|releases/latest/download/$m|not found waits and asks again",
]
PIPE = re.compile(r"(?<!\|)\|(?!\|)\s*(?:[A-Za-z_]+=\S+\s+)*[ef]?grep\s+(?:-\S+\s+)*?-[A-Za-z]*q")
STOP = re.compile(r"\|\|\s*(?:\{\s*(?:echo|printf)\b.*?(?:return|exit) [1-9]|die\b|fail\b|return [1-9]\b|exit [1-9]\b|missing=)", re.S)

def places(text):
    """(line number, whole command) of every `| grep -q`, comments left out."""
    lines = text.split("\n")
    i = 0
    while i < len(lines):
        start, joined = i, lines[i]
        while joined.rstrip().endswith("\\") and i + 1 < len(lines):
            i += 1
            joined = joined.rstrip()[:-1] + " " + lines[i].strip()
        if not joined.lstrip().startswith("#") and PIPE.search(joined):
            yield start + 1, joined.strip()
        i += 1

def is_open(cmd):
    m = PIPE.search(cmd)
    return re.match(r"(if|while|elif)\b", cmd) is not None or not STOP.search(cmd, m.end())

for cmd, want in [
    ("if printf '%s\\n' \"$n\" | grep -qx BAD; then", True),
    ("if ! list | grep -qx \"$p\"; then", True),
    ("list | grep -q x && found=1", True),
    ("list | grep -qx \"$i\" || { ID=\"$i\"; break; }", True),
    ("list | grep -qxF \"$f\" || die \"no $f\"", False),
    ("list | grep -qx \"$a\" || missing=\"$missing $a\"", False),
    ("list | grep -q x || { echo no >&2; return 1; }", False),
]:
    if [is_open(c) for _, c in places(cmd)] != [want]:
        sys.exit(f"found-stays-found: the lint itself: {cmd!r} should be {'open' if want else 'closed'}")
assert not list(places("grep -q X <<<\"$text\"\n# a | grep -q b")), "the lint itself"

def places_of(entry):
    m = re.search(r"\((\d+) places\)$", entry)
    return int(m.group(1)) if m else 1

used, bad, n = {}, [], 0
for f in sorted({p for g in FILES for p in glob.glob(os.path.join(root, g))}):
    name = os.path.relpath(f, root)
    for line, cmd in places(open(f).read()):
        n += 1
        if not is_open(cmd):
            continue
        hit = next((c for c in CLOSED if c.split("|", 1)[0] == name and c.split("|", 1)[1].rsplit("|", 1)[0] in cmd), None)
        if hit and used.get(hit, 0) < places_of(hit):
            used[hit] = used.get(hit, 0) + 1
        else:
            bad.append(f"{name}:{line}: {cmd[:150]}")
for b in bad:
    print(f"  FAIL: {b}\n        found can read as not found here: grep -q … <<<\"$text\", or a line in CLOSED that says why it stops", file=sys.stderr)
for c in CLOSED:
    if used.get(c, 0) != places_of(c):
        print(f"  FAIL: CLOSED names {places_of(c)} place(s), there are {used.get(c, 0)}: {c}", file=sys.stderr)
        bad.append(c)
print(f"  {n} places, {len(CLOSED)} closed by reason, {len(bad)} open")
sys.exit(1 if bad else 0)
PY

tmp="$(mktemp -d "${TMPDIR:-/tmp}/found-stays-found.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin"
cat > "$tmp/bin/gh" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
    "secret list") echo "TAURI_SIGNING_PRIVATE_KEY 2026-01-01" ;;
    "release view") [ -z "${GH_DOWN:-}" ] || { echo "no connection" >&2; exit 1; }; echo SHA256SUMS ;;
    "release download") while [ $# -gt 0 ]; do [ "$1" != --dir ] || echo "the lines it has" > "$2/SHA256SUMS"; shift; done; exit 0 ;;
esac
i=0; while [ "$i" -lt 40000 ]; do echo "ANOTHER_NAME_$i x"; i=$((i + 1)); done
EOF
chmod +x "$tmp/bin/gh"
fn() { sed -n "/^$2() {/,/^}/p" "$1"; }
{ echo 'set -euo pipefail; log() { echo "$*"; }; die() { echo "STOP: $*"; exit 1; }; REPO=o/r'; fn scripts/sign-daemon.sh gh_secrets_check; echo gh_secrets_check; } > "$tmp/secrets.sh"
{ echo 'set -euo pipefail; die() { echo "STOP: $*"; exit 1; }; REPO=o/r SUMS_NAME=SHA256SUMS'; fn scripts/linux-sums.sh download_sums; echo 'download_sums v1.0.0 "$1" && echo "has it" || echo "has none"'; } > "$tmp/sums.sh"
want() { if [ "$2" = "$3" ]; then echo "  PASS: $1"; else echo "  FAIL: $1: got '$2'" >&2; fail=1; fi; }
run() { PATH="$tmp/bin:$PATH" bash "$@" 2>/dev/null | cut -c1-8 | head -1 || true; }
want "sign-daemon: the old signing secret, first in a long list, stops it" "$(run "$tmp/secrets.sh")" "STOP: o/"
mkdir -p "$tmp/d"
want "linux-sums: SHA256SUMS, first in a long list, is there" "$(run "$tmp/sums.sh" "$tmp/d")" "has it"
want "linux-sums: a list it can't read stops it, never 'has none'" "$(GH_DOWN=1 run "$tmp/sums.sh" "$tmp/d")" "STOP: ca"

[ "$fail" = 0 ] && echo "found-stays-found: ok" || { echo "found-stays-found: FAILED" >&2; exit 1; }
