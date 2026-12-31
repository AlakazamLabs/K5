#!/usr/bin/env bash
# Every file of the tree that holds one of our update keys is known, and holds
# them all. The files are found by their content (git grep for each key line of
# UPDATER_KEYS, plain and in Tauri's wrapped form), so a copy nobody thought of
# fails here by its name. Known are the files `updater-key-ceremony.sh pubkeys`
# writes (its own list, `pubkeys --files`) and the two below that hold a key for
# another reason. While the list holds a stand-in line, this fails too: a
# release's gates stay red until the real key is in.
#   bash tests/packaging/update-key-copies.sh
# Needs python3 and git; no cargo, no network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-key-copies.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
pass=0; fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /' >&2; fail=$((fail + 1)); }

look() { # <tree (a git checkout)>: one line per thing wrong, exit 1; else a summary
    bash "$ROOT/scripts/updater-key-ceremony.sh" pubkeys --root "$1" --files > "$tmp/written" || return 1
    python3 -I - "$1" "$tmp/written" <<'PY'
import base64, re, subprocess, sys
root, written = sys.argv[1], set(open(sys.argv[2]).read().split())
# Holds a key, but isn't a verifier's list: which keys it holds, and why.
OTHER = {
    ".k2/signer.toml": "the CI signer's one key, the first primary",
    "src/renderer/lib/brand-values.test.ts": "a test that names three of them on purpose",
}
TAURI = "src-tauri/tauri.conf.json"
read = lambda f: open("%s/%s" % (root, f), errors="replace").read()
src = read("crates/k2-release-keys/src/lib.rs")
block = src[src.index("// BEGIN UPDATER_KEYS"):src.index("// END UPDATER_KEYS")]
keys = re.findall(r'key_id: "([0-9A-F]{16})",\s*public_key_b64: "([^"]+)"', block)
lines, bad = [k[1] for k in keys], []
if len(lines) < 2:
    sys.exit("UPDATER_KEYS holds %d keys" % len(lines))
def holding(text):
    r = subprocess.run(["git", "-C", root, "grep", "-lF", "-e", text], capture_output=True, text=True)
    if r.returncode > 1:
        sys.exit("git grep: " + r.stderr)
    return set(r.stdout.split("\n")) - {""}
found = set().union(*(holding(l) for l in lines))
for f in sorted(found - written - set(OTHER)):
    bad.append("%s holds an update key, and `updater-key-ceremony.sh pubkeys` doesn't write it: a new key would be missing there" % f)
for f in sorted(written - {TAURI}):
    at = [read(f).find(l) for l in lines]
    if -1 in at or at != sorted(at):
        bad.append("%s doesn't hold every key of UPDATER_KEYS, in their order" % f)
for f in sorted(set(OTHER) - found):
    bad.append("%s holds no update key any more: take it off this test's list (%s)" % (f, OTHER[f]))
for i, (kid, line) in enumerate(keys):
    wrapped = base64.b64encode(("untrusted comment: minisign public key: %s\n%s\n" % (kid, line)).encode()).decode()
    if holding(wrapped) != ({TAURI} if i == 0 else set()):
        bad.append("%s in Tauri's wrapped form is in %s" % (kid, sorted(holding(wrapped)) or "no file"))
    if base64.b64decode(line)[2:10] == b"NOTAREAL":
        bad.append("UPDATER_KEYS holds a stand-in line (%s), not a key: put the real key in (`pubkeys`) before anything is released" % kid)
print("\n".join(bad) if bad else "%d keys, %d files write them, %d hold one for another reason" % (len(keys), len(written), len(OTHER)))
sys.exit(1 if bad else 0)
PY
}

echo "== this tree =="
if look "$ROOT" > "$tmp/out" 2>&1; then pass "$(tail -1 "$tmp/out")"; else fail "the copies of the update keys" "$(cat "$tmp/out")"; fi

echo "== the look itself, on a small tree with keys of its own =="
F="$tmp/tree"; mkdir "$F"
for f in $(bash "$ROOT/scripts/updater-key-ceremony.sh" pubkeys --files) crates/k2-brand/src/ours.rs .k2/signer.toml src/renderer/lib/brand-values.test.ts; do
    mkdir -p "$F/$(dirname "$f")"; cp "$ROOT/$f" "$F/$f"
done
key() { python3 -I -c 'import base64, secrets; print(base64.b64encode(b"Ed" + secrets.token_bytes(40)).decode())'; }
A="$(key)"; B="$(key)"; C="$(key)"; N="$(key)"
printf 'public = "%s"\n' "$A" > "$F/.k2/signer.toml"; printf "const k = '%s'\n" "$A" > "$F/src/renderer/lib/brand-values.test.ts"
git -C "$F" init -q; write() { bash "$ROOT/scripts/updater-key-ceremony.sh" pubkeys --root "$F" "$@" > /dev/null; git -C "$F" add -A -f; }
says() { # <what> <text>: the look fails and says it
    if look "$F" > "$tmp/out" 2>&1; then fail "$1" "it passed"
    elif [ "$(grep -c . "$tmp/out")" = 1 ] && grep -qF -- "$2" "$tmp/out"; then pass "$1"; else fail "$1" "$(cat "$tmp/out")"; fi
}
write "$A" "$B" "$C"
if look "$F" > "$tmp/out" 2>&1; then pass "a whole tree passes"; else fail "a whole tree" "$(cat "$tmp/out")"; fi
write "$A" "$B" "$N" "$C"
if look "$F" > "$tmp/out" 2>&1; then pass "and with a key more"; else fail "with a key more" "$(cat "$tmp/out")"; fi
mkdir -p "$F/tools"; printf 'KEYS="%s %s %s"\n' "$A" "$B" "$C" > "$F/tools/fetch.sh"; git -C "$F" add -A -f
says "a copy nobody knows is found by its name" "tools/fetch.sh holds an update key"
rm "$F/tools/fetch.sh"; git -C "$F" add -A -f
sed "s#$N ##" "$F/scripts/provision-k5-server.sh" > "$tmp/p" && cat "$tmp/p" > "$F/scripts/provision-k5-server.sh"
says "a known copy without the new key" "scripts/provision-k5-server.sh doesn't hold every key"
write "$A" "$B" "$N" "$C"
S="$(python3 -I -c 'import base64, hashlib; print(base64.b64encode(b"EdNOTAREAL" + hashlib.sha256(b"no secret key exists for this line").digest()).decode())')"
write --stand-in "$A" "$B" "$S" "$C"
says "a stand-in line keeps it red" "holds a stand-in line"

echo; echo "update-key-copies.sh: $pass passed, $fail failed"
[ "$fail" = 0 ]
