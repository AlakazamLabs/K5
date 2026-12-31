#!/usr/bin/env bash
# provision-k5-server.sh — turn a fresh Linux box into a K5 server.
#
# K5's front for scripts/provision-k2-server.sh (the hosted provisioner and
# the self-host runbook-as-code). This script does what is K5's own and
# hands the rest to that one, which runs in its K5 mode:
#
#   1. Finds K5's release on K5's own signed feed: dl.k5.dev first; only
#      when it gives no answer (no connection, TLS or timeout error, HTTP 404
#      or 5xx) the same file from the release repo's GitHub releases (the
#      k5-feed tag for the newest, v<version> for a release's own files).
#      Any other answer is refused, never sent to GitHub. The rule of the
#      daemon's own updater (crates/k2-client/src/update_fallback.rs).
#   2. Fetches the release's k5 program (k5-cli-linux-<arch>) and checks it
#      BEFORE it ever runs: a prehashed minisign signature (.sig2) by one of
#      K5's update keys whose signed comment names exactly that file and
#      version (U2), its sha256 (.sha256), and K5's brand mark in its bytes.
#      A K2 release (older than 0.47.0, as K2's own feed names) or another
#      brand's program is refused. K5 shares K2's update keys, so the
#      version and the mark are what tell them apart.
#   3. Refuses a box that runs K2: a K2 server moves in place with K5's
#      `k5-cli-linux-<arch> daemon install --from-k2` (docs/k5-server-move.md),
#      never by provisioning over it.
#   4. --dry-run: runs the checked program's own `daemon install --dry-run`
#      and prints the plan. Nothing on the box is changed: no package,
#      user, file or unit (only a temporary folder, removed again). Any user
#      may run it.
#   5. Else, as root: provision-k2-server.sh in its K5 mode does the box
#      the same way as for K2 (packages, the service user, frpc, the
#      supervisor unit as a SYSTEM unit with the same hardening, the root
#      helper with its checks, tunnel.json, readiness, Apps, Sew, the
#      callback), with three K5 steps in place of K2's:
#        - the daemon and the k5 program: the checked program's
#          `daemon install --manifest-url file://<the checked manifest>
#          --no-service --bin-dir ~/.local/bin`, run as the service user. It
#          verifies the daemon again (U2 signature, sha256, K5's brand mark)
#          and refuses to replace another product's daemon;
#        - the root helper: the release's own install-root-helper.sh (K5's
#          copy, dl.k5.dev with the same GitHub fallback), which checks the
#          helper with the root-helper keys;
#        - the command: /usr/local/bin/k5 is root's own copy of K5's
#          command, unpacked from the checked program (never a link to a
#          file the service user can rewrite), and
#          /usr/local/bin/k2 a link to it; K5's home is ~/.k5.
#
# Usage (as root on Ubuntu 22.04/24.04, Debian 12, or Raspberry Pi OS 64;
# --dry-run as any user):
#
#   ./provision-k5-server.sh --dry-run          # check and print the plan
#   K5_VERSION=0.47.6 ./provision-k5-server.sh --dry-run
#   K2_TUNNEL_TOKEN=k2c_... K2_SUBDOMAIN=alice ./provision-k5-server.sh
#   ./provision-k5-server.sh --bake [--with-db] # golden image
#   ./provision-k5-server.sh --allow-not-ready  # a deliberate non-App box
#   curl -fsSL https://dl.k5.dev/k5/install-server.sh | sudo bash
#                                               # piped, the same; words go
#                                               # after `bash -s --`. The
#                                               # newest release's copy
#                                               # (k5-feed.sh installer)
#
# Environment: every variable provision-k2-server.sh reads (K2_TUNNEL_TOKEN,
# K2_SUBDOMAIN, K2_RUN_USER, K2_UNIT_NAME, K2_HOSTED_CLAIM, K2_SKIP_APPS,
# K2_SKIP_SEW, K2_CALLBACK_URL, …), plus:
#   K5_VERSION   pin a K5 release (x.y.z, or a test release x.y.z-rc.N);
#                default the newest on K5's feed. K2_VERSION is ignored here.
#   K5_ROOT_HELPER_INSTALLER_FILE  a local install-root-helper.sh (K5's copy,
#                scripts/brand/root-helper-copy.sh with K2_BRAND_DIR=brand/k5)
#                instead of the release's, as K2_ROOT_HELPER_BIN is for the
#                helper itself. The helper it installs is still the release's,
#                checked against the root-helper keys. (0.47.5's test releases
#                need it: their installer stops on an x.y.z-rc.N version.)
#
# provision-k2-server.sh and lib/provision-k5-mode.sh are taken from beside
# this script only when it was started from a real file, both there have the
# K5 mode, and nobody but their owner can write to them or their folders (so
# not from /tmp). Else (piped, or the script alone in a folder, whatever else
# lies there) they come from the release repo at the release's own tag
# (v<version>/scripts/, over https; they carry no signature of their own),
# which has the K5 mode from K5_FIRST_PROVISION_VERSION on.
#
# Exit: 0 done (or the dry run's plan printed), 1 refused or failed (the
# lines say why; a refusal before the hand-over changed nothing), 2 usage.
#
# Tests: tests/packaging/provision-k5-server.sh (the checks and refusals,
# hermetic), tests/linux/provision_k5_server_e2e.sh (a fresh Ubuntu 24.04
# systemd container, end to end).
set -euo pipefail
# Everything up to the matching } at the end is read before any of it runs:
# a download that is cut off does nothing, and no command below can eat the
# rest of a piped script.
{
# The file this was started from; empty when it was piped (curl … | bash).
SELF="${BASH_SOURCE[0]:-}"
[ -n "$SELF" ] && [ -f "$SELF" ] && [ ! -p "$SELF" ] || SELF=""
[ -n "$SELF" ] || exec </dev/null

# ── K5's feed and keys (brand/k5/brand.toml; the hermetic test pins each
# line to the brand file) ─────────────────────────────────────────────
K5_BRAND_ID="k5"
K5_DAEMON_FEED="https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json"
K5_DOWNLOADS="https://dl.k5.dev/k5/releases/download"
K5_RELEASE_REPO="AlakazamLabs/K5"
K5_RELEASE_REPO_NAMES="Alakazam-211/K2 AlakazamLabs/K5"
K5_FEED_TAG="k5-feed"
K5_UPDATE_PUBKEYS="RWRpK+630xTKdopKvlpWVqvnEwqyK1CZ+F5deeRjpGA2ywyWS8NnOrpv RWQlqbL30xZY/fU1urbKBchhtcGIDz2d8bT1Ptd5kNeiJ4PJ/Zlkoc8d RWSdo7x2IP/ombtFV31LEyVQZ/8RRlSaeXYV1JKMWoJMCn/hP82x5fHb RWSkAlEaeKUBUZhQA52GoMLa0rt8KLdEoto26gLHRpm9QIC5ColsvG/Y"
# Releases before this one are K2's: a manifest naming one is K2's feed.
K5_FIRST_VERSION="0.47.0"
# The first release whose provision-k2-server.sh has the K5 mode (needed
# only when that script is fetched from the release's tag).
K5_FIRST_PROVISION_VERSION="0.47.7"

GITHUB_ORIGIN="https://github.com"
GITHUB_ASSET_ORIGINS="https://objects.githubusercontent.com https://release-assets.githubusercontent.com"
RAW_ORIGIN="https://raw.githubusercontent.com"
FETCH_PROTO="=https"
MAX_REDIRS=5

log() { printf '\033[1;36m[provision-k5]\033[0m %s\n' "$*"; }
die() { printf '\033[1;31m[provision-k5] ERROR:\033[0m %s\n' "$*" >&2; exit 1; }
usage() {
	if [ -n "$SELF" ]; then sed -n '2,/^set -euo pipefail$/p' "$SELF" | sed -e '$d' -e 's/^# \{0,1\}//'
	else echo "usage: curl -fsSL https://dl.k5.dev/k5/install-server.sh | sudo bash -s -- [--dry-run] [--bake] [--with-db] [--allow-not-ready]   (the full help: save the script and run it with --help)"; fi
}

DRY_RUN=0
PASS=()
for _arg in "$@"; do
	case "$_arg" in
		--dry-run) DRY_RUN=1 ;;
		--bake|--with-db|--allow-not-ready) PASS+=("$_arg") ;;
		-h|--help) usage; exit 0 ;;
		*) echo "provision-k5-server.sh: unknown argument: $_arg (--help)" >&2; exit 2 ;;
	esac
done

# Hermetic tests only: local stand-ins for the feed, the download host,
# GitHub, the keys and the service user's home, on http. Honoured only with --dry-run, so a test
# key never installs anything.
if [ -n "${K5_PROVISION_TEST:-}" ]; then
	[ "$DRY_RUN" = 1 ] || die "K5_PROVISION_TEST is for the hermetic tests' dry runs only"
	K5_DAEMON_FEED="${K5_TEST_FEED:-$K5_DAEMON_FEED}"
	K5_DOWNLOADS="${K5_TEST_DOWNLOADS:-$K5_DOWNLOADS}"
	GITHUB_ORIGIN="${K5_TEST_GITHUB_ORIGIN:-$GITHUB_ORIGIN}"
	GITHUB_ASSET_ORIGINS="${K5_TEST_GITHUB_ASSET_ORIGIN:-$GITHUB_ASSET_ORIGINS}"
	RAW_ORIGIN="${K5_TEST_RAW_ORIGIN:-$RAW_ORIGIN}"
	K5_UPDATE_PUBKEYS="${K5_TEST_PUBKEYS:-$K5_UPDATE_PUBKEYS}"
	FETCH_PROTO="=http,https"
fi
GITHUB_BASE="$GITHUB_ORIGIN/$K5_RELEASE_REPO/releases/download"

if [ "$DRY_RUN" != 1 ] && [ "$(id -u)" != 0 ]; then
	die "run as root (cloud-init runcmd or sudo); --dry-run checks and prints the plan as any user"
fi

case "$(uname -m)" in
	x86_64|amd64) ARCH="x86_64" ;;
	aarch64|arm64) ARCH="aarch64" ;;
	*) die "unsupported arch: $(uname -m)" ;;
esac
[ "$(uname -s)" = Linux ] || [ -n "${K5_PROVISION_TEST:-}" ] || die "K5 servers are Linux (this is $(uname -s))"
PLATFORM="linux-$ARCH"
K5_ASSET="k5-cli-$PLATFORM"

# ── refuse a K2 box ──────────────────────────────────────────────────
RUN_USER="${K2_RUN_USER:-k2}"
RUN_HOME=""
if id "$RUN_USER" >/dev/null 2>&1; then
	RUN_HOME="$(getent passwd "$RUN_USER" | cut -d: -f6)"
fi
[ -n "$RUN_HOME" ] || RUN_HOME="/home/$RUN_USER"
[ -z "${K5_PROVISION_TEST:-}" ] || RUN_HOME="${K5_TEST_RUN_HOME:-$RUN_HOME}"
# Before anything is installed or fetched.
# K2's home: a ~/.k2 folder, or a link anywhere but ~/.k5 (a K5 daemon
# links ~/.k2 -> ~/.k5 on a fresh box; that one is K5's own).
if { [ -L "$RUN_HOME/.k2" ] && [ "$(readlink "$RUN_HOME/.k2")" != "$RUN_HOME/.k5" ]; } \
	|| { [ ! -L "$RUN_HOME/.k2" ] && [ -e "$RUN_HOME/.k2" ]; }; then
	echo "$RUN_HOME/.k2 is here: this box has K2's home (a K2 server, or one moved from K2 that keeps it)." >&2
	echo "A K2 server moves to K5 in place, as root, with K5's own program: k5-cli-linux-$ARCH daemon install --from-k2 <release folder> (docs/k5-server-move.md; k5 study server-move)." >&2
	echo "A moved server updates itself. Nothing was downloaded or changed." >&2
	exit 1
fi

# ── tools ────────────────────────────────────────────────────────────
_missing=""
for _t in curl minisign python3; do
	command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
done
command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 || _missing="$_missing sha256sum"
if [ -n "$_missing" ]; then
	if [ "$DRY_RUN" != 1 ] && command -v apt-get >/dev/null 2>&1; then
		log "installing what the checks need:$_missing"
		export DEBIAN_FRONTEND=noninteractive
		apt-get update -qq
		apt-get install -y -qq curl minisign python3 ca-certificates coreutils >/dev/null
	else
		die "missing:$_missing (install them first; the dry run installs nothing)"
	fi
fi

sha256_of() {
	if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi
}

W="$(mktemp -d)" || die "mktemp failed"
cleanup() { rm -rf "$W"; }
trap cleanup EXIT

# ── fetching: the download host, then GitHub ─────────────────────────
FB_WHY=""
SOURCES=""

# where <url>: its scheme and host, printable characters only.
where() {
	local w
	case "$1" in
		*://*) w="${1#*://}"; w="${1%%://*}://${w%%[/?#]*}" ;;
		*) w="${1%%[/?#]*}" ;;
	esac
	printf '%s' "$w" | LC_ALL=C tr -cd '[:graph:]'
}
tag_ok() { [[ "$1" =~ ^v[0-9][A-Za-z0-9.-]*$ ]]; }
segment_ok() { [[ "$1" =~ ^[A-Za-z0-9._+-]+$ ]] && [ "$1" != . ] && [ "$1" != .. ]; }

# github_url_ok <url>: on GitHub's asset hosts, or
# <origin>/<a repo name>/releases/download/<v-tag or k5-feed>/<file>, no
# query or fragment.
github_url_ok() {
	local u="$1" o r rest tail tag file
	for o in $GITHUB_ASSET_ORIGINS; do
		case "$u" in "$o"/*) return 0 ;; esac
	done
	case "$u" in "$GITHUB_ORIGIN"/*) ;; *) return 1 ;; esac
	rest="${u#"$GITHUB_ORIGIN"/}"
	case "$rest" in *[?#]*) return 1 ;; esac
	for r in $K5_RELEASE_REPO_NAMES; do
		case "$rest" in "$r/releases/download/"*) ;; *) continue ;; esac
		tail="${rest#"$r/releases/download/"}"
		tag="${tail%%/*}"
		file="${tail#*/}"
		[ "$tag/$file" = "$tail" ] || continue
		{ tag_ok "$tag" || [ "$tag" = "$K5_FEED_TAG" ]; } && segment_ok "$file" && return 0
	done
	return 1
}

# dl_fetch <url> <file>: 0 an answer to take (2xx; the checks still
# decide), 1 no answer (curl failed, HTTP 404 or 5xx), 2 refused (any other
# status). FB_WHY says which.
dl_fetch() {
	local code rc=0
	code="$(curl -q -sS -L --proto "$FETCH_PROTO" --proto-redir "$FETCH_PROTO" --max-redirs 10 \
		--retry 3 --retry-delay 2 --connect-timeout 20 -o "$2" -w '%{http_code}' "$1" 2>"$W/curl.err")" || rc=$?
	if [ "$rc" != 0 ]; then
		FB_WHY="no answer (curl exit $rc: $(head -c 200 "$W/curl.err" | tr '\n' ' '))"
		return 1
	fi
	case "$code" in
		2[0-9][0-9]) return 0 ;;
		404|5[0-9][0-9]) FB_WHY="HTTP $code"; return 1 ;;
		*) FB_WHY="HTTP $code"; return 2 ;;
	esac
}

# github_fetch <url> <file>: each redirect followed only after
# github_url_ok, at most MAX_REDIRS. 1 curl failed; 2 refused.
github_fetch() {
	local u="$1" f="$2" n=0 next
	github_url_ok "$u" || { echo "$(where "$u") is not the release repo's GitHub release; nothing was sent there" >&2; return 2; }
	while :; do
		next="$(curl -q --no-location --proto "$FETCH_PROTO" -fsS --retry 3 --retry-delay 2 --connect-timeout 20 \
			-o "$f" -w '%{redirect_url}' "$u")" || return 1
		[ -n "$next" ] || return 0
		n=$((n + 1))
		[ "$n" -le "$MAX_REDIRS" ] || { echo "GitHub redirected more than $MAX_REDIRS times; stopped there" >&2; return 2; }
		github_url_ok "$next" || { echo "GitHub redirected to $(where "$next"), which is not the release repo or GitHub's asset hosts; nothing was sent there" >&2; return 2; }
		u="$next"
	done
}

# fallback_for <url>: the GitHub twin of a K5 feed or download URL
# (update_fallback::fallback_for_with), or nothing.
fallback_for() {
	local u="$1" rest tag file
	if [ "$u" = "$K5_DAEMON_FEED" ]; then
		printf '%s/%s/%s\n' "$GITHUB_BASE" "$K5_FEED_TAG" "${u##*/}"
		return 0
	fi
	case "$u" in "$K5_DOWNLOADS"/*) ;; *) return 1 ;; esac
	rest="${u#"$K5_DOWNLOADS"/}"
	tag="${rest%%/*}"
	file="${rest#*/}"
	[ "$tag/$file" = "$rest" ] && tag_ok "$tag" && segment_ok "$file" || return 1
	printf '%s/%s/%s\n' "$GITHUB_BASE" "$tag" "$file"
}

# fetch_k5 <url> <file>: K5's download host, and only when it gives no
# answer the same file from GitHub. A refused answer stops everything.
fetch_k5() {
	local url="$1" f="$2" gh rc=0
	dl_fetch "$url" "$f" || rc=$?
	case "$rc" in
		0) SOURCES="$SOURCES ${url##*/}=$(where "$url")"; return 0 ;;
		2) die "$url answered $FB_WHY: refused. Only no answer (no connection, HTTP 404 or 5xx) falls back to GitHub. Nothing was changed." ;;
	esac
	gh="$(fallback_for "$url")" || die "$url: $FB_WHY, and it has no GitHub fallback. Nothing was changed."
	log "$(where "$url") gave no answer for ${url##*/} ($FB_WHY); fetching the same file from GitHub: $gh"
	rm -f "$f"
	github_fetch "$gh" "$f" || die "the GitHub fallback failed too: $gh. Nothing was changed."
	SOURCES="$SOURCES ${url##*/}=github"
}

# ── checks ───────────────────────────────────────────────────────────
# ver_lt <a> <b>: a is older (x.y.z, x.y.z-rc.N below x.y.z).
ver_lt() {
	python3 -I -c '
import re, sys
def key(v):
    m = re.fullmatch(r"v?(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?", v)
    if not m:
        return None
    a, b, c, rc = m.groups()
    return (int(a), int(b), int(c), 0 if rc is not None else 1, int(rc or 0))
x, y = key(sys.argv[1]), key(sys.argv[2])
sys.exit(0 if x is None or (y is not None and x < y) else 1)
' "$1" "$2"
}

# brand_mark_of <file>: the brand id its 32-byte mark names (k2_brand::mark
# find_mark_in: the prefix, an id of [a-z0-9-], then only NULs; two
# different marks or none: "none").
brand_mark_of() {
	python3 -I -c '
import sys
data = open(sys.argv[1], "rb").read()
prefix, found, at = b"K5_BRAND_MARK=", None, 0
while True:
    at = data.find(prefix, at)
    if at < 0:
        break
    block = data[at:at + 32]
    at += 1
    if len(block) < 32:
        continue
    rest = block[len(prefix):]
    n = rest.find(b"\0")
    ident = rest[:n] if n >= 0 else rest
    if not ident or n < 0 or any(c not in b"abcdefghijklmnopqrstuvwxyz0123456789-" for c in ident) or rest[n:].strip(b"\0"):
        continue
    if found is None:
        found = ident
    elif found != ident:
        found = b""
        break
print(found.decode() if found else "none")
' "$1"
}

# verify_sig <file> <minisig> <asset> <version>: prehashed only, one of
# K5's update keys, the signed comment naming exactly this asset and
# version (install.rs verify, install-daemon.sh's verify).
verify_sig() {
	local bin="$1" sigf="$2" asset="$3" ver="$4" k tc files vers
	[ -n "$K5_UPDATE_PUBKEYS" ] || { echo "no update key to check with" >&2; return 1; }
	case "$(sed -n 2p "$sigf")" in
		RU[QRST]*) ;;
		*) echo "The signature is not a prehashed minisign signature." >&2; return 1 ;;
	esac
	for k in $K5_UPDATE_PUBKEYS; do
		if tc=$(minisign -V -P "$k" -m "$bin" -x "$sigf" -Q 2>/dev/null); then
			files=$(printf '%s\n' "$tc" | tr '\t' '\n' | grep '^file:' || true)
			vers=$(printf '%s\n' "$tc" | tr '\t' '\n' | grep '^version:' || true)
			[ "$files" = "file:$asset" ] || { echo "The signature is for '${files#file:}', not $asset." >&2; return 1; }
			[ "$vers" = "version:$ver" ] || { echo "The signature is for version '${vers#version:}', not $ver." >&2; return 1; }
			return 0
		fi
	done
	echo "Not signed by a K5 update key." >&2
	return 1
}

# ── 1. the release ───────────────────────────────────────────────────
WANT="${K5_VERSION:-}"
WANT="${WANT#v}"
if [ -n "$WANT" ]; then
	[[ "$WANT" =~ ^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})(-rc\.[1-9][0-9]{0,3})?$ ]] \
		|| die "K5_VERSION must look like 0.47.6 or 0.47.6-rc.1 (got '$K5_VERSION')"
	MANIFEST_URL="$K5_DOWNLOADS/v$WANT/daemon-latest.json"
else
	MANIFEST_URL="$K5_DAEMON_FEED"
fi
RUN="$W/release"
mkdir -p "$RUN"
log "reading K5's release: $MANIFEST_URL"
fetch_k5 "$MANIFEST_URL" "$RUN/daemon-latest.json"
MVER="$(python3 -I -c '
import json, sys
try:
    v = json.load(open(sys.argv[1])).get("version", "")
except Exception:
    v = ""
print(v if isinstance(v, str) else "")
' "$RUN/daemon-latest.json")"
MVER="${MVER#v}"
[[ "$MVER" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] || die "the manifest names no K5 version ('$MVER'). Nothing was changed."
[ -z "$WANT" ] || [ "$MVER" = "$WANT" ] || die "asked for $WANT, the manifest is $MVER. Nothing was changed."
if ver_lt "$MVER" "$K5_FIRST_VERSION"; then
	die "the manifest names $MVER, a K2 release, not K5's (K5 starts at $K5_FIRST_VERSION): refused, a wrong feed. Nothing was changed."
fi
python3 -I -c '
import json, sys
a = json.load(open(sys.argv[1])).get("artifacts", {}).get(sys.argv[2]) or {}
sys.exit(0 if all(isinstance(a.get(k), str) and a.get(k) for k in ("url", "sha256", "sig2")) else 1)
' "$RUN/daemon-latest.json" "$PLATFORM" \
	|| die "K5 $MVER has no signed daemon for $PLATFORM (no url, sha256 or sig2 in its manifest). Nothing was changed."
log "K5 $MVER"

# ── 2. the k5 program, checked before it runs ────────────────────────
BASE="$K5_DOWNLOADS/v$MVER"
fetch_k5 "$BASE/$K5_ASSET" "$RUN/$K5_ASSET"
fetch_k5 "$BASE/$K5_ASSET.sig2" "$RUN/$K5_ASSET.sig2"
fetch_k5 "$BASE/$K5_ASSET.sha256" "$RUN/$K5_ASSET.sha256"
if ! _why="$(verify_sig "$RUN/$K5_ASSET" "$RUN/$K5_ASSET.sig2" "$K5_ASSET" "$MVER" 2>&1)"; then
	die "K5 PROGRAM NOT VERIFIED ($K5_ASSET $MVER): $_why Refusing. Nothing was changed."
fi
_want_sha="$(awk '{print $1; exit}' "$RUN/$K5_ASSET.sha256")"
_got_sha="$(sha256_of "$RUN/$K5_ASSET")"
[ -n "$_want_sha" ] && [ "$_want_sha" = "$_got_sha" ] \
	|| die "K5 PROGRAM NOT VERIFIED: its sha256 is $_got_sha, the release says '${_want_sha}'. Refusing. Nothing was changed."
_mark="$(brand_mark_of "$RUN/$K5_ASSET")"
[ "$_mark" = "$K5_BRAND_ID" ] \
	|| die "K5 PROGRAM NOT VERIFIED: $K5_ASSET carries the brand mark '$_mark', not K5's: refused, another product's program. Nothing was changed."
chmod 0755 "$RUN/$K5_ASSET"
log "checked $K5_ASSET: K5 update key, file:$K5_ASSET version:$MVER, sha256, brand $_mark"

# ── 3. the root helper's installer ───────────────────────────────────
if [ -n "${K5_ROOT_HELPER_INSTALLER_FILE:-}" ]; then
	[ -f "$K5_ROOT_HELPER_INSTALLER_FILE" ] || die "K5_ROOT_HELPER_INSTALLER_FILE names no file: $K5_ROOT_HELPER_INSTALLER_FILE"
	cp "$K5_ROOT_HELPER_INSTALLER_FILE" "$RUN/install-root-helper.sh"
	log "the root helper's installer: $K5_ROOT_HELPER_INSTALLER_FILE (given), not the release's"
else
	fetch_k5 "$BASE/install-root-helper.sh" "$RUN/install-root-helper.sh"
fi
grep -q 'dl.k5.dev\|K2_FALLBACK_REPO' "$RUN/install-root-helper.sh" \
	|| [ -n "${K5_PROVISION_TEST:-}" ] \
	|| die "install-root-helper.sh of $MVER is not K5's copy. Nothing was changed."

# The service user runs the program (never root): the folder is readable,
# never writable, by anyone but root.
chmod 0755 "$W" "$RUN"
chmod 0644 "$RUN/daemon-latest.json" "$RUN/$K5_ASSET.sig2" "$RUN/$K5_ASSET.sha256" "$RUN/install-root-helper.sh"

# ── 4. the shared provisioner ────────────────────────────────────────
# has_k5_mode <folder>: both scripts are there, parse, and have the K5 mode.
# (A K2 provision-k2-server.sh of before it would install K2.)
has_k5_mode() {
	[ -f "$1/provision-k2-server.sh" ] && [ -f "$1/lib/provision-k5-mode.sh" ] \
		&& grep -q '^K2_PROVISION_PRODUCT=' "$1/provision-k2-server.sh" && grep -q '^k5_mode_init() {' "$1/lib/provision-k5-mode.sh" \
		&& bash -n "$1/provision-k2-server.sh" 2>/dev/null && bash -n "$1/lib/provision-k5-mode.sh" 2>/dev/null
}
# others_can_write <folder>: somebody besides the owner can change the two
# scripts there, or put others in their place.
others_can_write() {
	[ -n "$(find -H "$1" "$1/lib" "$1/provision-k2-server.sh" "$1/lib/provision-k5-mode.sh" -prune \( -perm -020 -o -perm -002 \) -print 2>&1)" ]
}
PARTNER=""
if [ -n "$SELF" ]; then
	SCRIPT_DIR="$(cd "$(dirname "$SELF")" && pwd)"
	if has_k5_mode "$SCRIPT_DIR" && others_can_write "$SCRIPT_DIR"; then
		log "$SCRIPT_DIR/provision-k2-server.sh: not used, its group or others can write there (chmod -R go-w $SCRIPT_DIR if that folder is yours alone)"
	elif has_k5_mode "$SCRIPT_DIR"; then
		PARTNER="$SCRIPT_DIR/provision-k2-server.sh"
		PARTNER_FROM="$PARTNER"
	elif [ -e "$SCRIPT_DIR/provision-k2-server.sh" ]; then
		log "$SCRIPT_DIR/provision-k2-server.sh has no K5 mode: not used"
	fi
fi
if [ -z "$PARTNER" ]; then
	# (A test release x.y.z-rc.N has what x.y.z has.)
	ver_lt "${MVER%%-*}" "$K5_FIRST_PROVISION_VERSION" \
		&& die "K5 $MVER's tag has no K5 provisioning (from $K5_FIRST_PROVISION_VERSION on); run this from a checkout with provision-k2-server.sh beside it. Nothing was changed."
	PARTNER_FROM="$RAW_ORIGIN/$K5_RELEASE_REPO/v$MVER/scripts/provision-k2-server.sh"
	PARTNER="$RUN/provision-k2-server.sh"
	mkdir -m 0755 "$RUN/lib"
	for _f in provision-k2-server.sh lib/provision-k5-mode.sh; do
		curl -q --no-location --proto "$FETCH_PROTO" -fsS --retry 3 --retry-delay 2 --connect-timeout 20 -o "$RUN/$_f" \
			"$RAW_ORIGIN/$K5_RELEASE_REPO/v$MVER/scripts/$_f" \
			|| die "could not fetch scripts/$_f of v$MVER. Nothing was changed."
		chmod 0644 "$RUN/$_f"
	done
	has_k5_mode "$RUN" || die "$PARTNER_FROM has no K5 mode, or doesn't parse. Nothing was changed."
fi

UNIT="${K2_UNIT_NAME:-k2-daemon}.service"
if [ "$DRY_RUN" = 1 ]; then
	log "dry run: the program's own plan (daemon install --dry-run)"
	_as=()
	if [ "$(id -u)" = 0 ] && id "$RUN_USER" >/dev/null 2>&1; then
		_as=(runuser -u "$RUN_USER" -- env -i HOME="$RUN_HOME" PATH=/usr/local/bin:/usr/bin:/bin LC_ALL=C)
	fi
	${_as[@]+"${_as[@]}"} "$RUN/$K5_ASSET" daemon install --manifest-url "file://$RUN/daemon-latest.json" \
		--no-service --bin-dir "$RUN_HOME/.local/bin" --dry-run </dev/null \
		|| die "the k5 program's dry run failed (above). Nothing was changed."
	echo
	echo "K5 $MVER for $PLATFORM: nothing was changed. A real run, as root, would:"
	echo "  release files:  from$SOURCES"
	echo "  k5 program:     $K5_ASSET checked (K5 update key, file:$K5_ASSET version:$MVER, sha256, brand $_mark)"
	echo "  service user:   $RUN_USER (home $RUN_HOME; made if missing; K5's home $RUN_HOME/.k5)"
	echo "  daemon:         $K5_ASSET daemon install --no-service --bin-dir $RUN_HOME/.local/bin (as $RUN_USER; signature, sha256 and brand mark checked again)"
	echo "  root helper:    install-root-helper.sh of $MVER --user $RUN_USER --unit $UNIT --scope system"
	echo "  unit:           /etc/systemd/system/$UNIT (system unit, User=$RUN_USER, KillMode=process, RestartPreventExitStatus=77)"
	echo "  command:        /usr/local/bin/k5 (root's own copy, from the checked program), /usr/local/bin/k2 -> /usr/local/bin/k5"
	echo "  then:           provision-k2-server.sh in its K5 mode ($PARTNER_FROM)${PASS[*]+ with ${PASS[*]}}"
	exit 0
fi

log "handing over to provision-k2-server.sh (K5 mode)"
rc=0
K2_PROVISION_PRODUCT=k5 K2_VERSION="$MVER" \
	K5_CLI_BIN="$RUN/$K5_ASSET" K5_MANIFEST_URL="file://$RUN/daemon-latest.json" \
	K5_ROOT_HELPER_INSTALLER="$RUN/install-root-helper.sh" \
	bash "$PARTNER" ${PASS[@]+"${PASS[@]}"} || rc=$?
exit "$rc"
}
