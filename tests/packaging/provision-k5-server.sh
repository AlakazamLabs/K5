#!/usr/bin/env bash
# scripts/provision-k5-server.sh, hermetic: K5's feed and the checks it
# makes before anything runs, all in dry runs against a local stand-in for
# dl.k5.dev and GitHub (one http server, its paths /dl and /gh) with a
# throwaway minisign key.
#
# - the good release from the download host, then the same from GitHub
#   when the host gives no answer (404 or a dead host), never on a refusal
#   (403);
# - refused: an unsigned program (no .sig2), a key that isn't K5's, a
#   legacy (not prehashed) signature, a comment for another file or
#   version, a sha256 that differs, another brand's mark or none, a K2
#   release (K2's feed);
# - a box with K2's ~/.k2 is refused before anything is fetched;
# - the dry run changes nothing; a real run needs root; the test mode never
#   installs;
# - the feed, the download base, the repo names, the feed tag and the
#   update keys are brand/k5's (brand.toml, brand.rs, update_fallback.rs);
# - provision-k2-server.sh's K5 mode: prov_ver_lt orders test releases;
#   the K5 mode's command step (Linux);
# - what a K5 run says to a person: the k5 command and k5.dev, never k2's.
#
# Run with: bash tests/packaging/provision-k5-server.sh
# Bites: PROVISION_K5_SCRIPT names another copy of the front.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
FRONT="${PROVISION_K5_SCRIPT:-$ROOT/scripts/provision-k5-server.sh}"
PARTNER="$ROOT/scripts/provision-k2-server.sh"
MODE_LIB="$ROOT/scripts/lib/provision-k5-mode.sh"
FRONT_SRC="$FRONT"
command -v minisign >/dev/null || { echo "FAIL: minisign is needed" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is needed" >&2; exit 1; }
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
show() { printf '%s\n' "$1" | sed 's/^/      | /' >&2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/provision-k5-test.XXXXXX")"
SRV_PID=""
cleanup() { [ -z "$SRV_PID" ] || kill "$SRV_PID" 2>/dev/null || true; rm -rf "$WORK"; }
trap cleanup EXIT
TOOLS="$WORK/tools"; DATA="$WORK/data"; KEYS="$WORK/keys"
mkdir -p "$TOOLS" "$DATA" "$KEYS"
# The front and the partner's scripts in a folder only this user can write
# (a checkout's may be its group's, and then the front doesn't use them).
mkdir -p "$WORK/front/lib"; cp "$FRONT_SRC" "$WORK/front/provision-k5-server.sh"
cp "$PARTNER" "$WORK/front/"; cp "$MODE_LIB" "$WORK/front/lib/"; chmod -R go-w "$WORK/front"
FRONT="$WORK/front/provision-k5-server.sh"

case "$(uname -m)" in x86_64|amd64) ARCH=x86_64 ;; aarch64|arm64) ARCH=aarch64 ;; *) echo "FAIL: arch" >&2; exit 1 ;; esac
PLATFORM="linux-$ARCH"
ASSET="k5-cli-$PLATFORM"
REPO="AlakazamLabs/K5"
V="0.47.9"

# ── the stand-in web: files under $DATA, statuses from $WORK/rules ─────
cat >"$TOOLS/srv.py" <<'PY'
import http.server, os, sys
root, rules_file, log_file = os.path.realpath(sys.argv[1]), sys.argv[2], sys.argv[3]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def do_GET(self):
        with open(log_file, "a") as f:
            f.write(self.path + "\n")
        rules = []
        if os.path.exists(rules_file):
            rules = [l.split(None, 1) for l in open(rules_file).read().splitlines() if l.strip()]
        for prefix, status in ((r[1], r[0]) for r in rules if len(r) == 2):
            if self.path.startswith(prefix):
                self.send_response(int(status)); self.end_headers(); return
        p = os.path.realpath(os.path.join(root, self.path.lstrip("/")))
        if not p.startswith(root + os.sep) or not os.path.isfile(p):
            self.send_response(404); self.end_headers(); return
        body = open(p, "rb").read()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_address[1], flush=True)
s.serve_forever()
PY
RULES="$WORK/rules"; HITS="$WORK/hits"
: >"$RULES"; : >"$HITS"
python3 -I "$TOOLS/srv.py" "$DATA" "$RULES" "$HITS" >"$WORK/port" 2>/dev/null &
SRV_PID=$!
for _ in $(seq 1 50); do [ -s "$WORK/port" ] && break; sleep 0.1; done
PORT="$(head -n1 "$WORK/port")"
[ -n "$PORT" ] || { echo "FAIL: the stand-in web didn't start" >&2; exit 1; }
WEB="http://127.0.0.1:$PORT"
DLB="$WEB/dl/k5/releases/download"
FEED="$WEB/dl/k5/releases/latest/download/daemon-latest.json"
GHO="$WEB/gh"

# ── keys ───────────────────────────────────────────────────────────────
minisign -G -W -p "$KEYS/k5.pub" -s "$KEYS/k5.sec" >/dev/null
minisign -G -W -p "$KEYS/other.pub" -s "$KEYS/other.sec" >/dev/null
K5_PUB="$(sed -n 2p "$KEYS/k5.pub")"

# ── a release ──────────────────────────────────────────────────────────
# mark <id>: the 32-byte brand mark block (K5_BRAND_MARK=<id>, NULs).
mark() { python3 -I -c 'import sys; b=b"K5_BRAND_MARK="+sys.argv[1].encode(); sys.stdout.buffer.write(b+b"\0"*(32-len(b)))' "$1"; }
# program <file> <brand|none>: a stand-in k5 program; it records its words
# and prints a plan. The mark sits after `exit`, never read by bash.
program() {
	{
		printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s"\necho "FAKE k5 daemon install plan"\nexit 0\n' "$WORK/program-calls"
		[ "$2" = none ] || mark "$2"
		printf '\n'
	} >"$1"
	chmod 0755 "$1"
}
# sign <file> <file: name> <version> [key] [extra minisign flags]
sign() {
	local f="$1" name="$2" ver="$3" key="${4:-$KEYS/k5.sec}" hashed="${5:--H}"
	rm -f "$f.sig2"
	# shellcheck disable=SC2086
	minisign -S $hashed -s "$key" -m "$f" -x "$f.sig2" -t "$(printf 'timestamp:0\tfile:%s\tversion:%s' "$name" "$ver")" </dev/null >/dev/null
}
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi; }
manifest() { # manifest <dir> <version>
	cat >"$1/daemon-latest.json" <<EOF
{"version":"$2","artifacts":{"$PLATFORM":{"url":"$DLB/v$2/k2-daemon-$PLATFORM","sha256":"$(printf '%064d' 0)","sig2":"$DLB/v$2/k2-daemon-$PLATFORM.sig2"}}}
EOF
}
# release <dir> <version>: a good release's files in <dir>.
release() {
	local d="$1" ver="$2"
	mkdir -p "$d"
	manifest "$d" "$ver"
	program "$d/$ASSET" k5
	sign "$d/$ASSET" "$ASSET" "$ver"
	printf '%s  %s\n' "$(sha "$d/$ASSET")" "$ASSET" >"$d/$ASSET.sha256"
	printf '#!/usr/bin/env bash\n# brand k5 copy\nRELEASE_BASE="https://dl.k5.dev/k5/releases/download"\n' >"$d/install-root-helper.sh"
}
DL_DIR="$DATA/dl/k5/releases/download/v$V"
GH_DIR="$DATA/gh/$REPO/releases/download/v$V"
reset_web() {
	rm -rf "$DATA/dl" "$DATA/gh"
	release "$DL_DIR" "$V"
	mkdir -p "$DATA/dl/k5/releases/latest/download"
	cp "$DL_DIR/daemon-latest.json" "$DATA/dl/k5/releases/latest/download/daemon-latest.json"
	: >"$RULES"; : >"$HITS"; : >"$WORK/program-calls"
}

HOMEDIR="$WORK/home"
run() { # run <extra env…> -- [args]: the front's dry run in test mode
	local envs=()
	while [ "$#" -gt 0 ] && [ "$1" != -- ]; do envs+=("$1"); shift; done
	[ "${1:-}" != -- ] || shift
	OUT="$(env -u K5_VERSION K5_PROVISION_TEST=1 K5_TEST_FEED="$FEED" K5_TEST_DOWNLOADS="$DLB" \
		K5_TEST_GITHUB_ORIGIN="$GHO" K5_TEST_GITHUB_ASSET_ORIGIN="$WEB/assets" K5_TEST_PUBKEYS="$K5_PUB" \
		K5_TEST_RUN_HOME="$HOMEDIR" K2_RUN_USER=k5-provision-test-nobody ${envs[@]+"${envs[@]}"} \
		bash "$FRONT" "$@" 2>&1)" && RC=0 || RC=$?
}
expect_refused() { # expect_refused <label> <words in the output>
	if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -qF -- "$2" && ! [ -s "$WORK/program-calls" ]; then
		ok "$1"
	else
		bad "$1 (exit $RC, want 1 and '$2', the program never run)"; show "$OUT"
	fi
}

echo "== the good release =="
reset_web
mkdir -p "$HOMEDIR"
run -- --dry-run
if [ "$RC" = 0 ] && printf '%s' "$OUT" | grep -q "K5 $V for $PLATFORM: nothing was changed" \
	&& grep -q -- "daemon install --manifest-url file://.*/daemon-latest.json --no-service --bin-dir $HOMEDIR/.local/bin --dry-run" "$WORK/program-calls" \
	&& ! grep -q '^/gh/' "$HITS"; then
	ok "the newest from the download host: checked, then the program's own dry run"
else
	bad "good dry run (exit $RC)"; show "$OUT"; show "$(cat "$WORK/program-calls")"
fi
if [ -z "$(ls -A "$HOMEDIR")" ]; then ok "the dry run changed nothing in the service user's home"; else bad "the dry run wrote: $(ls -A "$HOMEDIR")"; fi
reset_web
run K5_VERSION=$V -- --dry-run
if [ "$RC" = 0 ] && grep -q "^/dl/k5/releases/download/v$V/daemon-latest.json$" "$HITS" && ! grep -q '/releases/latest/' "$HITS"; then
	ok "K5_VERSION pins the release's own manifest"
else
	bad "K5_VERSION (exit $RC)"; show "$OUT"; show "$(cat "$HITS")"
fi
reset_web
cp -R "$DL_DIR" "$DATA/dl/k5/releases/download/v0.47.8"
run K5_VERSION=0.47.8 -- --dry-run
expect_refused "a pinned version the manifest doesn't name" "the manifest is $V"

echo "== the GitHub fallback =="
reset_web
mkdir -p "$GH_DIR" "$DATA/gh/$REPO/releases/download/k5-feed"
cp "$DL_DIR"/* "$GH_DIR/"
cp "$DL_DIR/daemon-latest.json" "$DATA/gh/$REPO/releases/download/k5-feed/"
rm -rf "$DATA/dl"
run -- --dry-run
if [ "$RC" = 0 ] && grep -q "^/gh/$REPO/releases/download/k5-feed/daemon-latest.json$" "$HITS" \
	&& grep -q "^/gh/$REPO/releases/download/v$V/$ASSET$" "$HITS"; then
	ok "404 on the download host: the k5-feed tag, then the v$V release on GitHub"
else
	bad "fallback on 404 (exit $RC)"; show "$OUT"; show "$(cat "$HITS")"
fi
: >"$HITS"; : >"$WORK/program-calls"
run K5_TEST_DOWNLOADS="http://127.0.0.1:1/dl/k5/releases/download" K5_VERSION=$V -- --dry-run
# The dead host's URLs map to GitHub only from K5_DOWNLOADS itself, which
# is what the test set; the program comes from GitHub.
if [ "$RC" = 0 ] && grep -q "^/gh/$REPO/releases/download/v$V/$ASSET.sig2$" "$HITS"; then
	ok "a dead download host: the files from GitHub"
else
	bad "fallback on no answer (exit $RC)"; show "$OUT"
fi
reset_web
mkdir -p "$GH_DIR"; cp "$DL_DIR"/* "$GH_DIR/"
echo "403 /dl/k5/releases/download/v$V/$ASSET.sig2" >"$RULES"
run K5_VERSION=$V -- --dry-run
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'answered HTTP 403: refused' && ! grep -q '^/gh/' "$HITS"; then
	ok "a refusal (403) is never sent to GitHub"
else
	bad "403 (exit $RC)"; show "$OUT"; show "$(cat "$HITS")"
fi
reset_web
mkdir -p "$GH_DIR"; cp "$DL_DIR"/* "$GH_DIR/"
echo "503 /dl/k5/releases/download/v$V/" >"$RULES"
run K5_VERSION=$V -- --dry-run
if [ "$RC" = 0 ] && grep -q "^/gh/$REPO/releases/download/v$V/daemon-latest.json$" "$HITS"; then
	ok "a 5xx falls back to GitHub"
else
	bad "503 (exit $RC)"; show "$OUT"
fi

echo "== refusals: the k5 program =="
reset_web; rm -f "$DL_DIR/$ASSET.sig2"
run -- --dry-run
expect_refused "an unsigned program (no .sig2 anywhere)" "the GitHub fallback failed too"
reset_web; sign "$DL_DIR/$ASSET" "$ASSET" "$V" "$KEYS/other.sec"
run -- --dry-run
expect_refused "signed by a key that isn't K5's" "Not signed by a K5 update key"
reset_web; sign "$DL_DIR/$ASSET" "$ASSET" "$V" "$KEYS/k5.sec" "-l"
run -- --dry-run
expect_refused "a legacy (not prehashed) signature" "not a prehashed minisign signature"
reset_web; sign "$DL_DIR/$ASSET" "k2-daemon-$PLATFORM" "$V"
run -- --dry-run
expect_refused "a signature for another file" "The signature is for 'k2-daemon-$PLATFORM'"
reset_web; sign "$DL_DIR/$ASSET" "$ASSET" "0.47.8"
run -- --dry-run
expect_refused "a signature for another version" "The signature is for version '0.47.8'"
reset_web; printf '%s  %s\n' "$(printf '%064d' 1)" "$ASSET" >"$DL_DIR/$ASSET.sha256"
run -- --dry-run
expect_refused "a sha256 that differs" "its sha256 is"
for b in k2 acme none; do
	reset_web; program "$DL_DIR/$ASSET" "$b"; sign "$DL_DIR/$ASSET" "$ASSET" "$V"
	printf '%s  %s\n' "$(sha "$DL_DIR/$ASSET")" "$ASSET" >"$DL_DIR/$ASSET.sha256"
	run -- --dry-run
	expect_refused "a validly signed program with brand mark '$b'" "carries the brand mark '$b', not K5's"
done
reset_web
{ program "$DL_DIR/$ASSET" k5; mark k2 >>"$DL_DIR/$ASSET"; }
sign "$DL_DIR/$ASSET" "$ASSET" "$V"; printf '%s  %s\n' "$(sha "$DL_DIR/$ASSET")" "$ASSET" >"$DL_DIR/$ASSET.sha256"
run -- --dry-run
expect_refused "two different brand marks" "carries the brand mark 'none'"

echo "== refusals: the feed and the box =="
reset_web
manifest "$DATA/dl/k5/releases/latest/download" "0.46.21"
run -- --dry-run
expect_refused "K2's feed (a K2 release, 0.46.21)" "a K2 release, not K5's"
reset_web
echo '{"version":"0.47.9","artifacts":{}}' >"$DATA/dl/k5/releases/latest/download/daemon-latest.json"
run -- --dry-run
expect_refused "a manifest with no daemon for this platform" "has no signed daemon for $PLATFORM"
reset_web
mkdir -p "$HOMEDIR/.k2"
run -- --dry-run
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'daemon install --from-k2' && ! [ -s "$HITS" ]; then
	ok "a box with K2's ~/.k2 is refused before anything is fetched (pointed at --from-k2)"
else
	bad "K2 box (exit $RC)"; show "$OUT"; show "$(cat "$HITS")"
fi
# The refusal comes before the tools are looked for (as root they would be
# installed): with minisign missing, it is still the answer.
mkdir -p "$WORK/nomini"
for c in bash env uname id getent cut readlink sed grep awk cat rm mktemp dirname find tr head curl python3 sha256sum shasum; do
	p="$(command -v "$c" || true)"; [ -z "$p" ] || ln -s "$p" "$WORK/nomini/$c"
done
run PATH="$WORK/nomini" -- --dry-run
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'Nothing was downloaded or changed' && ! printf '%s' "$OUT" | grep -q 'missing:'; then
	ok "  and before any tool is looked for or installed"
else
	bad "K2 box without minisign (exit $RC)"; show "$OUT"
fi
rmdir "$HOMEDIR/.k2"
run PATH="$WORK/nomini" -- --dry-run
expect_refused "a fresh box without minisign: the dry run names it and installs nothing" "missing: minisign"
OUT="$(K5_PROVISION_TEST=1 bash "$FRONT" 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'dry runs only'; then ok "the test mode never installs"; else bad "test mode without --dry-run (exit $RC)"; show "$OUT"; fi
if [ "$(id -u)" != 0 ]; then
	OUT="$(bash "$FRONT" 2>&1)" && RC=0 || RC=$?
	if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'run as root'; then ok "a real run needs root"; else bad "not root (exit $RC)"; show "$OUT"; fi
fi
OUT="$(bash "$FRONT" --nope 2>&1)" && RC=0 || RC=$?
[ "$RC" = 2 ] && ok "an unknown word is usage (exit 2)" || { bad "unknown word (exit $RC)"; show "$OUT"; }

echo "== where the partner script comes from =="
# The release tag's two scripts, on the stand-in web.
RAW_DIR="$DATA/raw/$REPO/v$V/scripts"
partner_web() { reset_web; rm -rf "$DATA/raw"; mkdir -p "$RAW_DIR/lib"; cp "$PARTNER" "$RAW_DIR/"; cp "$MODE_LIB" "$RAW_DIR/lib/"; }
from_tag() { printf '%s' "$OUT" | grep -qF "in its K5 mode ($WEB/raw/$REPO/v$V/scripts/provision-k2-server.sh)" && grep -q "^/raw/$REPO/v$V/scripts/provision-k2-server.sh$" "$HITS" && grep -q "^/raw/$REPO/v$V/scripts/lib/provision-k5-mode.sh$" "$HITS"; }
# folder <name>: a folder to stand in, with scripts that would pass for the
# partner's (the K5 mode and all) and would say so if they ever ran.
folder() {
	B="$(cd "$WORK" && pwd -P)/$1"; mkdir -p "$B/lib"
	{ printf '#!/usr/bin/env bash\ntouch "%s/decoy-ran"\n' "$B"; cat "$PARTNER"; } >"$B/provision-k2-server.sh"
	cp "$MODE_LIB" "$B/lib/"
}
piped() { # piped <folder> <env…> -- [args]: `cat installer | bash -s -- args` from there
	local d="$1" envs=(); shift
	while [ "$#" -gt 0 ] && [ "$1" != -- ]; do envs+=("$1"); shift; done; shift
	OUT="$(cd "$d" && cat "${PIPE_FRONT:-$FRONT}" | env -u K5_VERSION K5_PROVISION_TEST=1 K5_TEST_FEED="$FEED" K5_TEST_DOWNLOADS="$DLB" \
		K5_TEST_GITHUB_ORIGIN="$GHO" K5_TEST_GITHUB_ASSET_ORIGIN="$WEB/assets" K5_TEST_PUBKEYS="$K5_PUB" K5_TEST_RAW_ORIGIN="$WEB/raw" \
		K5_TEST_RUN_HOME="$HOMEDIR" K2_RUN_USER=k5-provision-test-nobody ${envs[@]+"${envs[@]}"} bash -s -- "$@" 2>&1)" && RC=0 || RC=$?
}
partner_web; folder piped
piped "$B" -- --dry-run
[ "$RC" = 0 ] && from_tag && ok "piped: the partner script is the release tag's" || { bad "piped (exit $RC)"; show "$OUT"; show "$(cat "$HITS")"; }
! printf '%s' "$OUT" | grep -qF "$B" && [ ! -e "$B/decoy-ran" ] && ok "  and one that lies in the current folder is neither named nor run" || { bad "the current folder's script"; show "$OUT"; }
! printf '%s' "$OUT" | grep -qi 'unbound\|bash: line' && ok "  and no stray shell error is printed" || { bad "a stray line"; show "$OUT"; }
# A command that reads its input doesn't eat the rest of the piped script.
mkdir -p "$WORK/greedy"; printf '#!/bin/bash\ncat >/dev/null\necho "$*" >>"%s"\nexec "%s" "$@"\n' "$WORK/curl-calls" "$(command -v curl)" >"$WORK/greedy/curl"; chmod +x "$WORK/greedy/curl"
partner_web; piped "$B" PATH="$WORK/greedy:$PATH" -- --dry-run
[ "$RC" = 0 ] && from_tag && ok "piped: a command that reads its input can't eat the script" || { bad "greedy command (exit $RC)"; show "$OUT"; }
[ "$(grep -c '/raw/' "$WORK/curl-calls")" = 2 ] && ! grep -qv -- '--connect-timeout 20' "$WORK/curl-calls" && ok "every fetch gives up on a dead connection (--connect-timeout)" || { bad "a fetch without --connect-timeout"; show "$(cat "$WORK/curl-calls")"; }
# A download cut off anywhere runs nothing at all.
cut_ok=1
for part in 25 50 75 95 99; do
	head -c "$(($(wc -c <"$FRONT") * part / 100))" "$FRONT" >"$WORK/cut.sh"
	partner_web; PIPE_FRONT="$WORK/cut.sh" piped "$B" -- --dry-run
	[ "$RC" != 0 ] && [ ! -s "$HITS" ] && [ ! -s "$WORK/program-calls" ] || { cut_ok=0; bad "cut at $part%: exit $RC, fetched: $(tr '\n' ' ' <"$HITS")"; }
done
[ "$cut_ok" = 1 ] && ok "piped: a download that is cut off fails and runs nothing"
piped "$B" -- --help
[ "$RC" = 0 ] && printf '%s' "$OUT" | grep -q '^usage: curl ' && ok "piped: --help says how" || { bad "piped --help (exit $RC)"; show "$OUT"; }
partner_web; rm "$RAW_DIR/lib/provision-k5-mode.sh"; piped "$B" -- --dry-run
expect_fetch() { if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -qF -- "$2"; then ok "$1"; else bad "$1 (exit $RC)"; show "$OUT"; fi; }
expect_fetch "piped: a tag without the scripts stops the run, nothing changed" "could not fetch scripts/lib/provision-k5-mode.sh of v$V. Nothing was changed."
partner_web; echo '<html>a sign-in page</html>' >"$RAW_DIR/provision-k2-server.sh"; piped "$B" -- --dry-run
expect_fetch "piped: an answer that isn't the script is refused" "has no K5 mode, or doesn't parse"
partner_web; echo 'if true; then' >>"$RAW_DIR/lib/provision-k5-mode.sh"; piped "$B" -- --dry-run
expect_fetch "piped: a script that doesn't parse is refused" "has no K5 mode, or doesn't parse"
# From a real file: its own folder's scripts, only with the K5 mode.
partner_web; folder beside; cp "$FRONT" "$B/installer.sh"; chmod -R go-w "$B"
saved="$FRONT"; FRONT="$B/installer.sh"
run K5_TEST_RAW_ORIGIN="$WEB/raw" -- --dry-run
[ "$RC" = 0 ] && printf '%s' "$OUT" | grep -qF "in its K5 mode ($B/provision-k2-server.sh)" && ! grep -q '^/raw/' "$HITS" && ok "from a file with the partner beside it: that one, nothing fetched" || { bad "beside (exit $RC)"; show "$OUT"; }
for w in "g+w ." "o+w ." "o+w lib" "g+w provision-k2-server.sh" "o+w lib/provision-k5-mode.sh"; do
	partner_web; chmod "${w%% *}" "$B/${w#* }"
	run K5_TEST_RAW_ORIGIN="$WEB/raw" -- --dry-run
	[ "$RC" = 0 ] && from_tag && printf '%s' "$OUT" | grep -q "not used, its group or others can write there" && ok "  $w: not used, the release tag's instead" || { bad "writable by others: $w (exit $RC)"; show "$OUT"; }
	chmod -R go-w "$B"
done
partner_web; printf '#!/usr/bin/env bash\necho "K2 of before the K5 mode"\n' >"$B/provision-k2-server.sh"
run K5_TEST_RAW_ORIGIN="$WEB/raw" -- --dry-run
[ "$RC" = 0 ] && from_tag && printf '%s' "$OUT" | grep -q "has no K5 mode: not used" && ok "an older K2 script beside the file is not used (it would install K2)" || { bad "an old K2 script beside it (exit $RC)"; show "$OUT"; }
FRONT="$saved"

echo "== brand/k5's values =="
toml() { awk -v t="$1" -v k="$2" 'BEGIN{s=""} /^[[:space:]]*\[/{s=$0; gsub(/[[:space:]]/,"",s); next} s=="["t"]" { l=$0; sub(/^[[:space:]]*/,"",l); if (index(l,k" ")==1||index(l,k"=")==1) { if (match(l,/"[^"]*"/)) { print substr(l,RSTART+1,RLENGTH-2); exit } } }' "$ROOT/brand/k5/brand.toml"; }
var() { sed -n "s/^$1=\"\\(.*\\)\"\$/\\1/p" "$FRONT"; }
[ "$(var K5_DAEMON_FEED)" = "$(toml feeds daemon)" ] && ok "the feed is brand/k5's [feeds] daemon" || bad "K5_DAEMON_FEED '$(var K5_DAEMON_FEED)' vs '$(toml feeds daemon)'"
[ "$(var K5_DOWNLOADS)" = "$(toml feeds downloads)" ] && ok "the download base is brand/k5's [feeds] downloads" || bad "K5_DOWNLOADS"
[ "$(var K5_BRAND_ID)" = "$(sed -n 's/^id = "\(.*\)"$/\1/p' "$ROOT/brand/k5/brand.toml" | head -n1)" ] && ok "the brand id" || bad "K5_BRAND_ID"
keys_toml="$(sed -n '/^\[update\]/,/^\]/p' "$ROOT/brand/k5/brand.toml" | sed -n 's/.*pubkey = "\([^"]*\)".*/\1/p' | tr '\n' ' ' | sed 's/ $//')"
[ -n "$keys_toml" ] && [ "$(var K5_UPDATE_PUBKEYS)" = "$keys_toml" ] && ok "the update keys are brand/k5's [update] keys, in order" || { bad "K5_UPDATE_PUBKEYS"; show "$keys_toml"; }
names_rs="$(sed -n 's/^pub const RELEASE_REPO_NAMES: &\[&str\] = &\[\(.*\)\];$/\1/p' "$ROOT/crates/k2-client/src/brand.rs" | tr -d '",' )"
[ "$(var K5_RELEASE_REPO_NAMES)" = "$names_rs" ] && ok "the repo names are RELEASE_REPO_NAMES" || bad "K5_RELEASE_REPO_NAMES '$(var K5_RELEASE_REPO_NAMES)' vs '$names_rs'"
repo_rs="$(grep -A2 'macro_rules! release_repo' "$ROOT/crates/k2-client/src/brand.rs" | sed -n 's/^ *"\(.*\)"$/\1/p')"
[ "$(var K5_RELEASE_REPO)" = "$repo_rs" ] && ok "the repo is release_repo!()" || bad "K5_RELEASE_REPO vs '$repo_rs'"
tag_rs="$(sed -n 's/^pub const FALLBACK_FEED_TAG: &str = "\(.*\)";$/\1/p' "$ROOT/crates/k2-client/src/update_fallback.rs")"
[ "$(var K5_FEED_TAG)" = "$tag_rs" ] && ok "the feed tag is update_fallback's" || bad "K5_FEED_TAG vs '$tag_rs'"

echo "== provision-k2-server.sh's K5 mode =="
bash -n "$PARTNER" && ok "provision-k2-server.sh parses" || bad "provision-k2-server.sh syntax"
grep -q '^K2_PROVISION_PRODUCT=' "$PARTNER" && ok "it has the K5 mode line the front looks for" || bad "no K2_PROVISION_PRODUCT= line"
eval "$(sed -n '/^prov_ver_lt() {$/,/^}$/p' "$PARTNER")"
vl_ok=1
for c in "0.47.5-rc.6 0.47.5 0" "0.47.5 0.47.5-rc.6 1" "0.47.5-rc.2 0.47.5-rc.10 0" "0.47.5-rc.10 0.47.5-rc.2 1" \
	"0.45.3 0.45.4 0" "0.45.4 0.45.4 1" "0.47.6 0.47.5-rc.6 1" "0.9.0 0.10.0 0" "0.47.5-rc.6 0.47.5-rc.6 1"; do
	set -- $c
	if prov_ver_lt "$1" "$2"; then got=0; else got=1; fi
	[ "$got" = "$3" ] || { vl_ok=0; bad "prov_ver_lt $1 $2 gave $got, want $3"; }
done
[ "$vl_ok" = 1 ] && ok "prov_ver_lt orders releases and test releases"
OUT="$(env K2_PROVISION_PRODUCT=k5 bash -c 'log(){ :; }; die(){ echo "DIE: $*"; exit 1; }; K2_HOME=/nonexistent; . "$1"; k5_mode_init' _ "$MODE_LIB" 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q "provision-k5-server.sh's"; then ok "the K5 mode by hand (no checked program) is refused"; else bad "K5 mode by hand (exit $RC)"; show "$OUT"; fi
CR="$WORK/root"; mkdir -p "$CR/usr/local/bin"
# Stand-ins. The root helper's answers what the real one does before the
# daemon runs: `helper version`, and nothing else (caller_not_daemon: it takes
# cli-refresh from the running daemon alone). The lines below hold it to the
# real one's words. The k5 program is bytes with the command packed in them,
# after another gzip stream and something that only looks like one.
grep -q '"caller_not_daemon"' "$ROOT/crates/k2-root-helper/src/ctx.rs" && grep -q '"cliSha256": CLI_SHA256' "$ROOT/crates/k2-root-helper/src/core.rs" \
	&& ok "the stand-in helper's words are the real one's" || bad "the root helper's refusal or its version answer changed: fix the stand-in below"
mkdir -p "$CR/usr/local/libexec"
python3 -I - "$WORK/k5prog" "$WORK/command" "$V" <<'MAKE'
import gzip, os, sys
prog, command, v = sys.argv[1:]
text = ('#!/bin/bash\n# the shell command\nK2_CLI_VERSION="%s"\necho the packed copy\n' % v).encode() + os.urandom(300000).hex().encode()
open(command, "wb").write(text)
open(prog, "wb").write(os.urandom(5000) + b"\x1f\x8b\x08junk" + gzip.compress(b"help text" * 99) + os.urandom(700) + gzip.compress(text, 9) + os.urandom(4000))
MAKE
CMD_SHA="$(python3 -I -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$WORK/command")"
cat >"$CR/usr/local/libexec/k2-root-helper" <<'HELPER'
#!/bin/bash
echo "$*" >>"$HELPER_LOG"
case "$*" in
	"helper version") ;;
	"helper cli-refresh") echo "k2-root-helper: caller_not_daemon" >&2; exit 1 ;;
	*) echo "k2-root-helper: refused arguments" >&2; exit 1 ;;
esac
printf '{"name":"k2-root-helper","cliVersion":"%s","cliSha256":"%s"}\n' "$HELPER_VERSION" "$HELPER_SHA"
HELPER
chmod 0755 "$CR/usr/local/libexec/k2-root-helper"
export HELPER_LOG="$WORK/helper.log" HELPER_VERSION="$V" HELPER_SHA="$CMD_SHA"; : >"$HELPER_LOG"
cmd_step() { K2_INSTALL_ROOT="$CR" K2_HOME=/home/k2 K2_RUN_USER=k2 K2_VERSION="$V" K5_CLI_BIN="$WORK/k5prog" bash -c 'set -euo pipefail; log(){ :; }; die(){ echo "DIE: $*"; exit 1; }; . "$1"; k5_install_command' _ "$MODE_LIB" 2>&1; }
roots_copy() { [ -f "$CR/usr/local/bin/k5" ] && [ ! -L "$CR/usr/local/bin/k5" ] && cmp -s "$WORK/command" "$CR/usr/local/bin/k5" && [ -x "$CR/usr/local/bin/k5" ]; }
OUT="$(cmd_step)" && RC=0 || RC=$?
if [ "$RC" = 0 ] && roots_copy && [ "$(readlink "$CR/usr/local/bin/k2")" = /usr/local/bin/k5 ]; then
	ok "the command step: k5 is the checked program's own copy, never a link; k2 -> k5"
else
	bad "k5_install_command (exit $RC)"; show "$OUT"; ls -l "$CR/usr/local/bin" >&2 || true
fi
[ "$(sort -u "$HELPER_LOG")" = "helper version" ] && ok "the helper is asked only what it answers with no daemon running" || bad "the helper was asked: $(tr '\n' ';' <"$HELPER_LOG")"
[ "$(ls -A "$CR/usr/local/bin" | tr '\n' ' ')" = "k2 k5 " ] && ok "nothing else is left in /usr/local/bin" || bad "left: $(ls -A "$CR/usr/local/bin")"
OUT="$(cmd_step)" && RC=0 || RC=$?
[ "$RC" = 0 ] && roots_copy && ok "the command step again: unchanged" || { bad "second command step (exit $RC)"; show "$OUT"; }
ln -sfn /home/k2/.local/bin/k5-cli "$CR/usr/local/bin/k5"
OUT="$(cmd_step)" && RC=0 || RC=$?
[ "$RC" = 0 ] && roots_copy && ok "a link to the daemon user's program is replaced by root's copy" || { bad "an older link (exit $RC)"; show "$OUT"; }
rm -f "$CR/usr/local/bin/k5"
OUT="$(HELPER_SHA="$(printf '%064d' 7)" cmd_step)" && RC=0 || RC=$?
[ "$RC" = 1 ] && [ ! -e "$CR/usr/local/bin/k5" ] && [ "$(ls -A "$CR/usr/local/bin")" = k2 ] && ok "a program whose command isn't the helper's: nothing is written" || { bad "another command (exit $RC)"; show "$OUT"; }
OUT="$(HELPER_SHA='x"; touch /tmp/no' cmd_step)" && RC=0 || RC=$?
[ "$RC" = 1 ] && [ ! -e "$CR/usr/local/bin/k5" ] && ok "a helper with no plain sha256 stops provisioning" || { bad "a bad answer (exit $RC)"; show "$OUT"; }
OUT="$(HELPER_VERSION=0.47.1 cmd_step)" && RC=0 || RC=$?
[ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q "at 0.47.1, not $V" && ok "a command at another version stops provisioning" || { bad "another version (exit $RC)"; show "$OUT"; }
OUT="$(cmd_step)" && RC=0 || RC=$?
[ "$RC" = 0 ] && roots_copy && ok "and a re-run finishes it" || { bad "the re-run (exit $RC)"; show "$OUT"; }
rm -f "$CR/usr/local/bin/k2" "$CR/usr/local/bin/k5"; printf '#!/bin/bash\nK2_CLI_VERSION="0.46.21"\n' >"$CR/usr/local/bin/k2"
OUT="$(cmd_step)" && RC=0 || RC=$?
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'not a link to K5' && grep -q '0.46.21' "$CR/usr/local/bin/k2" && [ ! -e "$CR/usr/local/bin/k5" ]; then
	ok "K2's k2 command is never replaced, and nothing else changed"
else
	bad "K2's k2 (exit $RC)"; show "$OUT"
fi
rm -f "$CR/usr/local/bin/k2" "$CR/usr/local/bin/k5"; printf 'other\n' >"$CR/usr/local/bin/k5"
OUT="$(cmd_step)" && RC=0 || RC=$?
[ "$RC" = 1 ] && grep -q '^other$' "$CR/usr/local/bin/k5" && ok "another program at k5 is never replaced" || { bad "other k5 (exit $RC)"; show "$OUT"; }
H="$WORK/khome"; mkdir -p "$H/.k5"
k2s() { bash -c '. "$1"; k5_k2_home_is_k2s "$2"' _ "$MODE_LIB" "$H"; }
ln -s "$H/.k5" "$H/.k2"; if k2s; then bad "K5's own ~/.k2 -> ~/.k5 taken for K2's"; else ok "K5's own ~/.k2 -> ~/.k5 is not K2's"; fi
rm "$H/.k2"; mkdir "$H/.k2"; k2s && ok "a ~/.k2 folder is K2's" || bad "a ~/.k2 folder not taken for K2's"
rmdir "$H/.k2"; ln -s /elsewhere "$H/.k2"; k2s && ok "a ~/.k2 link elsewhere is K2's" || bad "a ~/.k2 link elsewhere"
rm "$H/.k2"; if k2s; then bad "no ~/.k2 taken for K2's"; else ok "no ~/.k2: not K2's"; fi
ln -s "$H/.k5" "$H/.k2"
run K5_TEST_RUN_HOME="$H" -- --dry-run
[ "$RC" = 0 ] && ok "the front: a box with K5's own ~/.k2 link is not refused" || { bad "front with K5's ~/.k2 link (exit $RC)"; show "$OUT"; }

echo "== what a K5 run says =="
# A person reads K5's command and K5's site: no `k2 <word>`, no k2.dev. The
# Linux user k2, k2-daemon.service and /usr/local/bin/k2 keep their names.
k2_words() { sed 's/sudo -iu k2 k5 /k5 /g' | grep -nE '(^|[^A-Za-z0-9_./$-])k2 [a-z<-]|k2\.dev' | grep -v 'K2_PROVISION_PRODUCT must be k2 or k5' || true; }
WORDS="$(sed -n '/^K2_PROVISION_PRODUCT=/,/^BAKE_ONLY=0$/p' "$PARTNER")"
# said <k2|k5> <block>: the block's own output with that product's words.
said() {
	env -i PATH="$PATH" K2_PROVISION_PRODUCT="$1" BLOCK="$WORDS"$'\n'"$2" bash -c 'set -euo pipefail
		log() { echo "$*"; }; die() { echo "DIE: $*"; exit 1; }; systemctl() { echo active; }
		K2_UNIT_NAME=k2-daemon K2_RUN_USER=k2 PORT=1 K2_SUBDOMAIN=alice MAIL_HELPER_LINE=m APPS_LINE=a SEW_LINE=s REC_LINE=r
		[ "$K2_PROVISION_PRODUCT" != k5 ] || K2_ADDRESS_ZONE=k5.dev
		eval "$BLOCK"' 2>&1 || true
}
END_BLOCK="$(sed -n '/^# ── 11\. summary/,$p' "$PARTNER")"
OUT="$(said k5 "$END_BLOCK")"
if printf '%s' "$OUT" | grep -qF 'sudo -iu k2 k5 users add <you> --role owner --keep-password' && printf '%s' "$OUT" | grep -qF 'sudo -iu k2 k5 connect login' \
	&& printf '%s' "$OUT" | grep -qF 'the k5.dev dashboard' && printf '%s' "$OUT" | grep -qF 'https://alice.k5.dev' && [ -z "$(printf '%s\n' "$OUT" | k2_words)" ]; then
	ok "the closing lines: the k5 command, as the server's user, and k5.dev"
else
	bad "the closing lines"; show "$OUT"
fi
OUT="$(said k2 "$END_BLOCK")"
if printf '%s' "$OUT" | grep -q '^    k2 users add <you> --role owner --keep-password   # prompts' && printf '%s' "$OUT" | grep -q '^    k2 connect login                 # pair purchased \*\.k2\.dev subdomain$' \
	&& printf '%s' "$OUT" | grep -qF 'https://alice.k2.dev' && ! printf '%s' "$OUT" | grep -q 'k5'; then
	ok "  and a K2 run's are K2's"
else
	bad "a K2 run's closing lines"; show "$OUT"
fi
# Every other line either script can print, with a K5 run's words filled in
# (what only a K2 run reaches is left out: steps 4 and 5 have K5's own).
VALUES="$(said k5 'for v in ${!SAY_@} K2_ADDRESS_ZONE; do printf "%s=%s\n" "$v" "${!v}"; done')"
OUT="$(python3 -I - "$PARTNER" "$MODE_LIB" "$VALUES" <<'SAID'
import re, sys
partner, mode, values = open(sys.argv[1]).read(), open(sys.argv[2]).read(), dict(l.split("=", 1) for l in sys.argv[3].splitlines())
values["K2_PRODUCT_NAME"] = "K5"
for own in ("k5_install_daemon_and_helper", "k5_install_command"):
    partner, n = re.subn(r"(?ms)^\t%s\nelse\n.*?^fi$" % own, "", partner)
    assert n == 1, own
count = 0
for text in (partner, mode):
    for line in text.splitlines():
        if line.lstrip().startswith("#") or not re.search(r"\b(log|die|echo|printf|sew_die|sew_timed|root_helper_die)\b|_LINE=", line):
            continue
        # Which command a run starts isn't something it says.
        line = re.sub(r"(k2_as_daemon_user|runuser) .*?(?=\|\||$)", "", line)
        print(re.sub(r"\$\{(\w+)(?::-[^}]*)?\}", lambda m: values.get(m[1], m[0] if ":-" not in m[0] else "<%s>" % m[1]), line).strip())
        count += 1
assert count > 150, count
SAID
)" && RC=0 || RC=$?
left="$(printf '%s\n' "$OUT" | k2_words)"
[ "$RC" = 0 ] && [ -z "$left" ] && ok "no other line of a K5 run says k2's command or k2.dev ($(printf '%s\n' "$OUT" | wc -l | tr -d ' ') lines)" || { bad "a K5 run still says (exit $RC):"; show "${left:-$OUT}"; }
[ "$(printf 'k2 users add\n  run: k2 app doctor\nas k2: k2 x\nat k2.dev\nuser k2\nunit k2-daemon.service\n/usr/local/bin/k2 -> x\nsudo -iu k2 k5 users add\n' | k2_words | wc -l | tr -d ' ')" = 4 ] && ok "  (the check finds the old words and leaves the user, the unit and the path)" || bad "k2_words itself"
reset_web; run -- --dry-run; plan="$OUT"
[ "$RC" = 0 ] && [ -z "$(printf '%s\n%s\n' "$plan" "$(bash "$FRONT" --help)" | k2_words)" ] && ok "nor do the front's plan and its --help" || { bad "the front (exit $RC)"; show "$(printf '%s\n%s\n' "$plan" "$(bash "$FRONT" --help)" | k2_words)"; }

echo "== install-root-helper.sh with a test release =="
# Its step 6 line, run alone under the script's own set -euo pipefail with
# the helper's answer for a test release: it must neither stop the install
# nor lose the version.
line="$(grep -F 'CHECK="$RUN_USER may run it:' "$ROOT/scripts/install-root-helper.sh")"
OUT="$(RUN_USER=k2 ANSWER='{"build":"K2_ROOT_HELPER_BUILD v=0.47.5-rc.6 proto=26","k2Version":"0.47.5-rc.6","protocol":26}' \
	bash -c 'set -euo pipefail; '"$line"'; printf "%s\n" "$CHECK"' 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 0 ] && [ "$OUT" = 'k2 may run it: "k2Version":"0.47.5-rc.6"' ]; then
	ok "a test release's helper answer doesn't end the root helper install"
else
	bad "install-root-helper.sh's check line with an rc (exit $RC)"; show "$OUT"
fi

echo
echo "provision-k5-server: $pass passed, $fail failed"
[ "$fail" = 0 ]
