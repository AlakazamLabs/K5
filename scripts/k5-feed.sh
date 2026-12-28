#!/usr/bin/env bash
# k5-feed.sh — K5's own update feeds, from the release step. bash 3.2.
#
# K5 (brand/k5) is not a GitHub-hosted brand: its app and daemon read
# dl.k5.dev ([package] update_feed, [feeds] daemon and downloads), our own
# download server (k2dl's feed mode). Its release is still made on GitHub
# first (release.sh Steps 9–10.6, never Latest); then this script
#   dl        puts every file of v<version> on dl.k5.dev, write-once under
#             download/v<version>/, then the two pointers (latest.json,
#             daemon-latest.json: the release's, with its GitHub download
#             URLs turned into the brand's download base, see feed_copies;
#             each .minisig first when given), and reads
#             EVERY file back over its public URL: the versioned files, the
#             pointers at the brand's own feed URLs, and every https URL the
#             two manifests name, each compared by sha256 with the release's;
#             Pulling a bad release: roll BOTH back, never delete: dl.k5.dev's
#             pointers with k2dl's ops rollback, and k5-feed with `github
#             <the good version> --rollback`. A missing file (404) makes K5
#             try the GitHub fallback, so a deleted dl.k5.dev pointer would
#             send installs to whatever k5-feed still names.
#   github    puts the same two pointer files (byte for byte what dl.k5.dev
#             serves) on the k5-feed tag of the release
#             repo (a prerelease, never Latest): the GitHub fallback K5 reads
#             when dl.k5.dev is down (only ever K5's own tag,
#             never releases/latest, never k2-feed), and reads them back;
#   complete  writes release-complete.json (the partner train's only
#             trigger, T1: version, tag, commit, the sha256 of each
#             SHA256SUMS file), uploads it to the release as its last file
#             and reads it back; check-complete is the Conductor's check.
#   installer puts scripts/provision-k5-server.sh of the tag v<version> on
#             dl.k5.dev under one fixed address, install-server.sh beside the
#             pointers (https://dl.k5.dev/k5/install-server.sh), and
#             install-server.sh.sha256 next to it, and reads both back. They
#             are k2dl pointers (replaceable, cached 60 s), not write-once
#             files. Only for the release installs are on: the public
#             daemon-latest.json must name v<version> already, so a held or
#             deferred release, an older one or a release candidate never
#             gets there. Only release-promote.sh runs it. The feed must
#             allow the two names (ops, once: k2dl feed pointers add <feed>
#             install-server.sh,install-server.sh.sha256). The sha256 shows a
#             damaged download; it is no signature.
#   beta      puts v<version>'s own latest.json and daemon-latest.json
#             (byte for byte the GitHub release's, its GitHub download URLs:
#             an rc's files are only there) on the fixed k5-beta-feed tag of
#             the release repo (a prerelease, never Latest), and reads them
#             back. K5 installs with "Get beta updates" on read it (the app
#             and the daemon). It takes a release candidate x.y.z-rc.N (the
#             ONLY feed an rc ever moves) and a final release (so beta users
#             move onto it). Never backwards (SemVer order, rc below its
#             release): a tag already on a newer or the same version is left
#             as it is, unless --rollback (and the tag is strictly newer). No
#             successor-note gate (only K5 installs read it); deferred legs
#             hold it like github (exit 5). Never touches dl.k5.dev, k5-feed,
#             k2-feed or Latest.
#
#   bash scripts/k5-feed.sh files <version> [--repo R] [--dir D]
#   bash scripts/k5-feed.sh dl <version> [--repo R] [--dir D] [--pointer-sigs DIR] [--dry-run]
#   bash scripts/k5-feed.sh dl <version> --files-only [--repo R] [--dir D] [--dry-run]
#       only the versioned files (download/v<version>/...), each read back; never a
#       pointer (put() itself refuses every other path in this mode)
#   bash scripts/k5-feed.sh github <version> [--repo R] [--rollback] [--dry-run]
#   bash scripts/k5-feed.sh complete <version> --commit <sha> [--repo R] [--dir D] [--dry-run]
#   bash scripts/k5-feed.sh check-complete <version> [--repo R]
#   bash scripts/k5-feed.sh installer <version> [--repo R] [--dry-run]
#   bash scripts/k5-feed.sh beta <version> [--repo R] [--rollback] [--dry-run]
#   bash scripts/k5-feed.sh local <dir> <version>
#
# files     Downloads v<version>'s files into D (default a temp folder) and
#           prints the per-release file list, after the checks of `local`.
# local     The checks alone, on files in <dir>: this checkout builds a
#           brand whose feeds are its own (not GitHub), <version> is 0.47.0
#           or above, both manifests name it, and every file the manifests
#           point at is in <dir> under the name the URL ends in, at the
#           brand's download base (feeds.downloads + /v<version>/),
#           and install-root-helper.sh is brand k5's copy (made by
#           scripts/brand/root-helper-copy.sh from this checkout).
#
# The k2dl upload token: K5_DL_TOKEN_FILE names a file holding it (the
# vault delivers it to the release lane on the release Mac; the token is
# scoped to this feed and host). It is read into a 0600 header file for
# curl and never printed or put on a command line. K5_DL_API overrides the
# API base (default https://<downloads host>/api/v1/feeds/<feed>; tests).
#
# Pointer signatures: --pointer-sigs DIR holds latest.json.minisig and
# daemon-latest.json.minisig (U2, file:<pointer>, version:<version>); each is
# checked with the source tree's update keys, then uploaded before its
# pointer (k2dl's signature-first rule). Without it the pointers go up
# unsigned, and a feed configured signature-required refuses them (409).
#
# Release order (hard): K5's pointers go live only after K2's successor
# note. 0.46.20's "K5 is ready" sheet shows only once the note is on K2's
# feed and past its notBefore; a K5 download that goes live first leaves a
# website install's "Switch from K2" waiting on a K2 that offers nothing
# (it times out). So `dl` uploads the versioned files (write-once, not
# discoverable; the note's own downloads need them there to verify), then
# moves latest.json and daemon-latest.json only when
# `k2-successor.sh live --k5-version <version>` passes: the note read from
# the public feed URL 0.46.20 reads, the same signature check, shown now.
# Otherwise it stops with exit 4 and moves nothing; `github` refuses up
# front the same way, except a real rollback (--rollback while the tag
# names a newer K5: it points back to a release that was already live). Publish the note (runbook 4.1/4.2), wait
# for its notBefore, then run dl again (the files already up are the same
# bytes, 200) and github.
#
# Any brand that is ours and on GitHub (k2, k5-preview) or a partner's:
# every verb says so and exits 0 with nothing done (release.sh calls it for
# every brand). Exit: 0 done, 1 refused or failed, 2 usage, 4 held: K2's
# successor note isn't live yet (nothing discoverable was moved), 5 held:
# the version has deferred legs in scripts/release-exceptions.tsv (dl put
# the versioned files up and moved no pointer; github and complete did
# nothing).
# Tests: tests/packaging/k5-feed.sh (gh and curl stand-ins).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
# shellcheck source=scripts/lib/release-repo.sh
source "$HERE/lib/release-repo.sh"

FIRST_K5="0.47.0"
FEED_TAG="k5-feed"
# The beta feed (`beta`): K5 installs with "Get beta updates" on read its
# two pointers (k2_client::update_channel names the same tag).
BETA_TAG="k5-beta-feed"
POINTERS="latest.json daemon-latest.json"
MARKER="release-complete.json"
# The server installer's fixed name on the download host (`installer`), its
# script in the repo, and the first release whose tag has the scripts it
# fetches (provision-k5-server.sh K5_FIRST_PROVISION_VERSION).
SERVER_INSTALLER="install-server.sh"
SERVER_INSTALLER_SRC="scripts/provision-k5-server.sh"
FIRST_SERVER_INSTALLER="0.47.7"
# The root helper's installer: brand k5's own copy (check_local).
ROOT_HELPER_INSTALLER="install-root-helper.sh"

die() { echo "k5-feed: $*" >&2; exit 1; }
usage() { grep '^#   bash scripts/k5-feed.sh ' "$0" | sed 's/^#   //' >&2; exit 2; }
py() { python3 -I "$@"; }

ver_ge() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        sub(/^v/, "", a); sub(/[-+].*$/, "", a)
        split(a, x, "."); split(b, y, ".")
        for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 0; if (x[i] + 0 < y[i] + 0) exit 1 }
        exit 0
    }'
}

# brand_toml <table> <key>: a string value of this checkout's brand file
# (K2_BRAND_DIR, else brand/k2), read without a TOML library (bash 3.2 Macs
# have python 3.9): `key = "value"` lines inside [table].
brand_toml() {
    local dir="${K2_BRAND_DIR:-brand/k2}"
    case "$dir" in /*) ;; *) dir="$ROOT/$dir" ;; esac
    awk -v t="[$1]" -v k="$2" '
        /^[[:space:]]*\[/ { sect = $0; gsub(/[[:space:]]/, "", sect); next }
        sect == t {
            line = $0; sub(/^[[:space:]]*/, "", line)
            if (index(line, k " ") == 1 || index(line, k "=") == 1) {
                if (match(line, /"[^"]*"/)) { print substr(line, RSTART + 1, RLENGTH - 2); exit }
            }
        }' "$dir/brand.toml"
}

# brand: sets BRAND_ID, APP_FEED, DAEMON_FEED, DOWNLOADS, DL_HOST, DL_FEED,
# or says this brand's releases stay on GitHub and exits 0.
brand() {
    BRAND_ID="$(node "$ROOT/scripts/brand-values.mjs" shell | sed -n "s/^BRAND_ID='\\(.*\\)'\$/\\1/p")"
    [ -n "$BRAND_ID" ] || die "can't read this checkout's brand id (scripts/brand-values.mjs shell)"
    APP_FEED="$(brand_toml package update_feed)"
    DAEMON_FEED="$(brand_toml feeds daemon)"
    DOWNLOADS="$(brand_toml feeds downloads)"
    case "$DOWNLOADS" in
        ""|https://github.com/*)
            echo "k5-feed: brand '$BRAND_ID' releases on GitHub (feeds.downloads ${DOWNLOADS:-unset}); nothing to do here"
            exit 0 ;;
    esac
    [ "$BRAND_ID" = k5 ] || { echo "k5-feed: brand '$BRAND_ID' is not K5: its own pipeline publishes its feeds; nothing to do here"; exit 0; }
    local rest="${DOWNLOADS#https://}"
    DL_HOST="${rest%%/*}"
    DL_FEED="$(printf '%s' "${rest#*/}" | cut -d/ -f1)"
    printf '%s\n' "$DL_FEED" | grep -Eq '^[a-z][a-z0-9-]{0,31}$' || die "feeds.downloads $DOWNLOADS names no k2dl feed id (https://<host>/<feed>/...)"
    for u in "$APP_FEED" "$DAEMON_FEED"; do
        case "$u" in "https://$DL_HOST/"*/latest.json|"https://$DL_HOST/"*/daemon-latest.json) ;;
            *) die "the brand's feed $u is not on $DL_HOST" ;; esac
    done
    [ "$(basename "$APP_FEED")" = latest.json ] && [ "$(basename "$DAEMON_FEED")" = daemon-latest.json ] \
        || die "the brand's feeds must end in latest.json and daemon-latest.json"
}

# k2dl limits each client IP (requests per minute, with a burst, and
# concurrent downloads) and answers 429 with Retry-After past them. So every
# k2dl request (put and fetch, across the parallel workers) is paced:
# K5_DL_PACE_MS (default 700, 0 = off) between request starts, one shared
# slot file in $WORK. A 429 or 5xx is tried again, up to 6 tries in all,
# waiting the server's Retry-After (integer seconds, at most 60) when it
# sends one, else try x K5_DL_BACKOFF seconds. No answer (000) is tried
# again the same way.
DL_TRIES=6

# dl_pace: wait for this request's start slot (K5_DL_PACE_MS after the last).
dl_pace() {
    local ms="${K5_DL_PACE_MS:-700}" s
    [ "$ms" -gt 0 ] || return 0
    s="$(python3 -I - "$WORK/dl-pace" "$ms" <<'PY'
import fcntl, sys, time
path, ms = sys.argv[1], int(sys.argv[2])
with open(path, "a+") as f:
    fcntl.flock(f, fcntl.LOCK_EX)
    f.seek(0)
    raw = f.read().strip()
    now = time.time()
    start = max(now, float(raw) if raw else 0.0)
    f.seek(0); f.truncate(); f.write(repr(start + ms / 1000.0)); f.flush()
    print("%.3f" % (start - now))
PY
)" || return 1
    sleep "$s"
}

# retry_wait <header file> <try>: seconds to wait before the next try: the
# last response's Retry-After (integer seconds, capped at 60), else
# try x K5_DL_BACKOFF.
retry_wait() {
    local ra
    ra="$(awk '/^HTTP\//{v=""} tolower($1)=="retry-after:"{v=$2} END{print v}' "$1" 2>/dev/null | tr -d '\r')"
    case "$ra" in
        ''|*[!0-9]*) echo $(($2 * 10#${K5_DL_BACKOFF:-5})) ;;
        *) if [ "${#ra}" -gt 2 ] || [ "$ra" -gt 60 ]; then echo 60; else echo $((10#$ra)); fi ;;
    esac
}

# fetch <url> <file>: a public URL, https only (redirects too), as clients do.
# Paced; 429, 5xx and no answer are tried again (above); anything else
# fails at once.
fetch() {
    local url="$1" out="$2" code try=1 hdr
    hdr="$(mktemp "$WORK/hdr.XXXXXX")" || return 1
    while :; do
        dl_pace || { rm -f "$hdr"; return 1; }
        : >"$hdr"
        code="$(curl -sSL --proto '=https' --proto-redir '=https' --max-redirs 10 --connect-timeout 20 \
            -D "$hdr" -o "$out" -w '%{http_code}' "$url")" || code="000"
        case "$code" in
            2??) rm -f "$hdr"; return 0 ;;
            429|5??|000)
                [ "$try" -lt "$DL_TRIES" ] || { echo "  ✗ $url: HTTP $code after $try tries" >&2; rm -f "$hdr"; return 1; }
                sleep "$(retry_wait "$hdr" "$try")"; try=$((try + 1)) ;;
            *) rm -f "$hdr"; return 1 ;;
        esac
    done
}

sha() { shasum -a 256 "$1" | awk '{print $1}'; }

# rc_cmp <a> <b>: gt, eq or lt in SemVer order for x.y.z and x.y.z-rc.N
# (0.47.5 < 0.47.6-rc.1 < 0.47.6-rc.2 < 0.47.6; rc.10 above rc.9), or bad
# when either isn't one of those two forms.
rc_cmp() {
    py - "$1" "$2" <<'PY'
import re, sys
def order(v):
    m = re.fullmatch(r"v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:-rc\.([1-9][0-9]*))?", v.strip())
    if not m:
        return None
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4)) if m.group(4) else float("inf"))
a, b = order(sys.argv[1]), order(sys.argv[2])
print("bad" if a is None or b is None else ("gt" if a > b else "eq" if a == b else "lt"))
PY
}

# note_live <version>: K2's successor note is live and shows (see "Release
# order"); prints why not and returns 1 otherwise. K5_FEED_SUCCESSOR_SCRIPT
# names a stand-in (tests only).
note_live() {
    local out
    if out="$(bash "${K5_FEED_SUCCESSOR_SCRIPT:-$HERE/k2-successor.sh}" live --k5-version "$1" 2>&1)"; then
        printf '%s\n' "$out" | sed 's/^/  /'
        return 0
    fi
    printf '%s\n' "$out" | sed 's/^/  /' >&2
    return 1
}

# feed_copies <dir> <out> <version>: the feed's copies of v<version>'s two
# manifests. release.sh writes them with the GitHub release's URLs (as for
# K2: Steps 8, 8.5, sign-daemon.sh, the Windows patch); the copies name the
# same files at the brand's download base instead: every string that starts
# https://github.com/<a release repo name>/releases/download/v<version>/
# becomes <feeds.downloads>/v<version>/ (the file name, which the update
# signatures name, is unchanged). Nothing else in them changes.
feed_copies() {
    local dir="$1" out="$2" v="$3" f
    mkdir -p "$out"
    for f in $POINTERS; do
        [ -f "$dir/$f" ] || die "$f is missing from v$v"
        py - "$dir/$f" "$out/$f" "$DOWNLOADS/v$v/" "$v" $K2_RELEASE_REPO_NAMES <<'PY' || die "can't make the feed's copy of $f"
import json, sys
src, dst, base, v, repos = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5:]
olds = ["https://github.com/%s/releases/download/v%s/" % (r, v) for r in repos]
def walk(x):
    if isinstance(x, dict):
        return {k: walk(y) for k, y in x.items()}
    if isinstance(x, list):
        return [walk(y) for y in x]
    if isinstance(x, str):
        for o in olds:
            if x.startswith(o):
                return base + x[len(o):]
    return x
m = json.load(open(src))
with open(dst, "w") as f:
    json.dump(walk(m), f, indent=2, ensure_ascii=False)
    f.write("\n")
PY
    done
}

# check_local <files dir> <version> <manifests dir>: see the header (the
# manifests checked are the feed's copies).
check_local() {
    local dir="$1" v="$2" mdir="$3" f got
    if printf '%s\n' "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*$'; then
        die "$v is a release candidate (a test release): dl.k5.dev, k5-feed and release-complete.json never carry one; it moves only the beta feed ($BETA_TAG): bash scripts/k5-feed.sh beta $v"
    fi
    printf '%s\n' "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "not a version: '$v' (x.y.z)"
    ver_ge "$v" "$FIRST_K5" || die "$v is a K2 version: K5's feeds carry $FIRST_K5 and above only"
    for f in $POINTERS; do
        [ -f "$mdir/$f" ] || die "$f is missing from v$v"
        got="$(py -c 'import json,sys; v=json.load(open(sys.argv[1])).get("version"); print(v if isinstance(v,str) else "")' "$mdir/$f")" \
            || die "$f is not JSON"
        [ "$got" = "$v" ] || die "$f names version '$got', not $v"
    done
    # The root helper's installer, which the daemon's install line fetches
    # from the brand's download base: brand k5's own copy (dl.k5.dev first,
    # the GitHub release as the fallback), the bytes this checkout's
    # scripts/brand/root-helper-copy.sh makes, never brand k2's file (which
    # fetches from GitHub only).
    [ -f "$dir/$ROOT_HELPER_INSTALLER" ] || die "$ROOT_HELPER_INSTALLER is missing from v$v (release.sh Step 9 attaches brand k5's copy)"
    bash "$ROOT/scripts/brand/root-helper-copy.sh" "$WORK/rh-copy/$ROOT_HELPER_INSTALLER" >/dev/null \
        || die "can't make brand k5's $ROOT_HELPER_INSTALLER (scripts/brand/root-helper-copy.sh, above)"
    cmp -s "$dir/$ROOT_HELPER_INSTALLER" "$WORK/rh-copy/$ROOT_HELPER_INSTALLER" \
        || die "v$v's $ROOT_HELPER_INSTALLER is not brand k5's copy (scripts/brand/root-helper-copy.sh with K2_BRAND_DIR=${K2_BRAND_DIR:-brand/k2}); re-attach it: bash scripts/brand/root-helper-copy.sh <file>, gh release upload v$v <file> --clobber"
    # Every https URL in the manifests: at the brand's download base for
    # this version, and the file is here.
    py - "$dir" "$DOWNLOADS/v$v/" "$mdir" $POINTERS <<'PY' || die "the manifests point outside v$v's files at the brand's download base (above)"
import json, os, sys
d, base, md, names = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
bad = []
def urls(x):
    if isinstance(x, dict):
        for v in x.values(): yield from urls(v)
    elif isinstance(x, list):
        for v in x: yield from urls(v)
    elif isinstance(x, str) and x.startswith("https://"):
        yield x
for n in names:
    m = json.load(open(os.path.join(md, n)))
    m.pop("successor", None)
    for u in urls(m):
        if not u.startswith(base) or "/" in u[len(base):] or not u[len(base):]:
            bad.append("%s names %s, not a file under %s" % (n, u, base))
        elif not os.path.isfile(os.path.join(d, u[len(base):])):
            bad.append("%s names %s, which v%s doesn't have" % (n, u, base.rstrip("/").rsplit("/v", 1)[-1]))
for b in bad:
    print("  " + b, file=sys.stderr)
sys.exit(1 if bad else 0)
PY
}

# release_files <version> <dir>: every file of the GitHub release v<version>.
release_files() {
    mkdir -p "$2"
    if [ -n "${K5_FEED_LOCAL_DIRS:-}" ]; then release_files_local "$1" "$2"; return; fi
    gh release download "v$1" -R "$REPO" -D "$2" --clobber >/dev/null || die "couldn't download v$1's files from $REPO"
}

# release_files_local <version> <dir>: the same files as release_files, but each
# one this machine already has is taken from K5_FEED_LOCAL_DIRS (folders, separated
# by ":") instead of downloaded, when its copy has exactly the size and sha256
# GitHub's own record of the asset names. Everything else, and any asset GitHub
# gives no sha256 for, is downloaded as before. The asset list comes from
# GitHub (read only). A folder that doesn't exist, or one name in two folders
# with different bytes, stops before anything is taken. The hash is always
# taken of the copy in <dir>, the file that is used, never of the original.
release_files_local() {
    local v="$1" out="$2" name size digest src got taken=0 fetched=0
    gh api "repos/$REPO/releases/tags/v$v" >"$WORK/rel-assets.json" || die "couldn't read v$v's asset list from $REPO"
    # One line per asset of the release: name, size, sha256 (empty when GitHub gives
    # none) and the one local file by that name (empty when there is none). Refused
    # here: an empty or missing folder, a name in two folders with different bytes,
    # a symlink or anything but a regular file under an asset's name.
    py - "$WORK/rel-assets.json" "v$v" "$out" <<'ASSETS' >"$WORK/rel-assets.tsv" || die "K5_FEED_LOCAL_DIRS or v$v's asset list refused (above)"
import hashlib, json, os, re, stat, sys
d = json.load(open(sys.argv[1]))
tag = sys.argv[2]
if d.get("tag_name") != tag or d.get("draft") or not d.get("assets"):
    sys.exit("  %s: tag %r, draft %r, %d assets" % (tag, d.get("tag_name"), d.get("draft"), len(d.get("assets") or [])))
dirs = os.environ["K5_FEED_LOCAL_DIRS"].split(":")
for x in dirs:
    if not x:
        sys.exit("  K5_FEED_LOCAL_DIRS has an empty folder name")
    if os.path.islink(x) or not os.path.isdir(x):
        sys.exit("  K5_FEED_LOCAL_DIRS: %r is not a folder" % x)
    if os.path.realpath(x) == os.path.realpath(sys.argv[3]):
        sys.exit("  K5_FEED_LOCAL_DIRS: %r is the folder the files are put in (--dir): they would be deleted before they are copied" % x)
def sha(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()
for a in d["assets"]:
    n = a.get("name") or ""
    if not n or n.startswith(".") or re.search(r"[/\\\s*?\[]", n):
        sys.exit("  an asset name %r" % n)
    dg = (a.get("digest") or "").lower()
    dg = dg[7:] if re.fullmatch(r"sha256:[0-9a-f]{64}", dg) else ""
    src, src_sha = "", ""
    for x in dirs:
        p = os.path.join(x, n)
        try:
            st = os.lstat(p)
        except FileNotFoundError:
            continue
        if stat.S_ISLNK(st.st_mode):
            sys.exit("  K5_FEED_LOCAL_DIRS: %s is a symlink (only regular files are taken)" % p)
        if not stat.S_ISREG(st.st_mode):
            sys.exit("  K5_FEED_LOCAL_DIRS: %s is not a regular file" % p)
        h = sha(p)
        if src and h != src_sha:
            sys.exit("  K5_FEED_LOCAL_DIRS: two different files named %s (%s and %s)" % (n, src, p))
        if not src:
            src, src_sha = p, h
    print("\x1f".join([n, str(int(a["size"])), dg, src]))
ASSETS
    # \x1f between the fields: an empty field (no sha256, no local file) must stay a field.
    while IFS=$'\x1f' read -r name size digest src; do
        rm -f "$out/$name"
        if [ -n "$src" ] && [ -n "$digest" ]; then
            cp "$src" "$out/$name" || die "couldn't copy $src"
            # The copy is the file that is used, so the copy is what is hashed.
            got="$(sha "$out/$name")"
            if [ "$(wc -c <"$out/$name" | tr -d ' ')" = "$size" ] && [ "$got" = "$digest" ]; then
                echo "  $name: taken from this machine, sha256 equals GitHub's record" >&2
                taken=$((taken + 1)); continue
            fi
            echo "  $name: this machine's copy is not GitHub's (sha256 $got): downloaded instead" >&2
            rm -f "$out/$name"
        elif [ -n "$src" ]; then
            echo "  $name: GitHub gives no sha256 for it: downloaded, not taken from this machine" >&2
        fi
        gh release download "v$v" -R "$REPO" -p "$name" -D "$out" --clobber >/dev/null || die "couldn't download $name of v$v"
        [ "$(wc -c <"$out/$name" | tr -d ' ')" = "$size" ] || die "$name of v$v: not $size bytes"
        if [ -n "$digest" ]; then
            [ "$(sha "$out/$name")" = "$digest" ] || die "$name of v$v: its sha256 is not GitHub's record"
            [ -n "$src" ] || echo "  $name: downloaded" >&2
        else
            [ -n "$src" ] || echo "  $name: downloaded (GitHub gives no sha256 for it)" >&2
        fi
        fetched=$((fetched + 1))
    done <"$WORK/rel-assets.tsv"
    echo "k5-feed: v$v's files: $taken taken from this machine (each sha256 equal to GitHub's record), $fetched downloaded" >&2
}

# release_files_anon <version> <dir>: every asset of the PUBLISHED release
# v<version>, anonymously: one GET of the releases API (no token: GH_TOKEN and
# GITHUB_TOKEN are dropped), then each asset from its browser_download_url,
# checked against the API's size and (when given) sha256 digest. For
# `dl --files-only` on a server whose gh may hold write scopes: no gh at all.
# K5_GH_API overrides https://api.github.com (tests).
release_files_anon() {
    local j="$WORK/release.json" name url size digest got
    mkdir -p "$2"
    env -u GH_TOKEN -u GITHUB_TOKEN curl -fsSL --proto '=https' --proto-redir '=https' --max-redirs 10 --connect-timeout 20 \
        -H 'Accept: application/vnd.github+json' -o "$j" "${K5_GH_API:-https://api.github.com}/repos/$REPO/releases/tags/v$1" \
        || die "couldn't read v$1 from GitHub's releases API (anonymous: at most 60 requests an hour)"
    py - "$j" "v$1" "$REPO" >"$WORK/assets.tsv" <<'ASSETS' || die "v$1 is not a published release with assets (above)"
import json, re, sys
d = json.load(open(sys.argv[1]))
tag, repo = sys.argv[2], sys.argv[3]
if d.get("tag_name") != tag or d.get("draft") or not d.get("assets"):
    sys.exit("  %s: tag %r, draft %r, %d assets" % (tag, d.get("tag_name"), d.get("draft"), len(d.get("assets") or [])))
prefix = "https://github.com/%s/releases/download/%s/" % (repo, tag)
for a in d["assets"]:
    n, u = a.get("name") or "", a.get("browser_download_url") or ""
    if not n or n.startswith(".") or re.search(r"[/\\\t\n\r]", n):
        sys.exit("  an asset name %r" % n)
    if not u.startswith(prefix) or re.search(r"\s", u):
        sys.exit("  %s: its download URL %r is not under %s" % (n, u, prefix))
    print("\t".join([n, u, str(a["size"]), a.get("digest") or ""]))
ASSETS
    while IFS=$'\t' read -r name url size digest; do
        env -u GH_TOKEN -u GITHUB_TOKEN curl -fsSL --proto '=https' --proto-redir '=https' --max-redirs 10 --connect-timeout 20 \
            -o "$2/$name" "$url" || die "couldn't download $name of v$1"
        [ "$(wc -c <"$2/$name" | tr -d ' ')" = "$size" ] || die "$name of v$1: not $size bytes"
        case "$digest" in sha256:*) got="$(sha "$2/$name")"; [ "sha256:$got" = "$digest" ] || die "$name of v$1: sha256 $got, GitHub says ${digest#sha256:}" ;; esac
    done <"$WORK/assets.tsv"
}

content_type() {
    case "$1" in
        *.dmg) echo application/x-apple-diskimage ;;
        *.tar.gz|*.tgz|*.gz) echo application/gzip ;;
        *.zip) echo application/zip ;;
        *.exe) echo application/vnd.microsoft.portable-executable ;;
        *.msi) echo application/x-msi ;;
        *.deb) echo application/vnd.debian.binary-package ;;
        *.rpm) echo application/x-rpm ;;
        *.AppImage) echo application/x-appimage ;;
        *.sig|*.sig2|*.minisig|*.sha256|*.txt|*.sh) echo text/plain ;;
        *) echo application/octet-stream ;;
    esac
}

# put <api path> <file>: one k2dl upload (PUT, sha256-checked by the host).
# 200/201 ok (the same bytes again is 200); anything else is said and fails.
# 429, 5xx and no answer are tried again (paced, up to 6 tries, waiting the
# Retry-After: see dl_pace). Uses per-call temp body and header files so
# bounded parallel uploads never collide.
put() {
    local path="$1" file="$2" code try=1 body hdr
    # --files-only: nothing but download/v<version>/<name> may be sent, at the
    # lowest level (the same token can move the pointers).
    if [ "${K5_FEED_FILES_ONLY:-0}" = 1 ]; then
        [ -n "${VERSION:-}" ] || { echo "  ✗ --files-only: no version: refusing to PUT $path" >&2; return 1; }
        case "$path" in
            "download/v$VERSION/"*/*|"download/v$VERSION/"|"download/v$VERSION/".*) echo "  ✗ --files-only: refusing to PUT $path" >&2; return 1 ;;
            "download/v$VERSION/"*) ;;
            *) echo "  ✗ --files-only: refusing to PUT $path (only download/v$VERSION/<file> is sent in this mode)" >&2; return 1 ;;
        esac
    fi
    body="$(mktemp "$WORK/put.XXXXXX")" || return 1
    hdr="$(mktemp "$WORK/hdr.XXXXXX")" || { rm -f "$body"; return 1; }
    while :; do
        dl_pace || { rm -f "$body" "$hdr"; return 1; }
        : >"$hdr"
        code="$(curl -sS -X PUT --proto '=https' --data-binary @"$file" \
            -H @"$AUTH" -H "Content-Type: $(content_type "$file")" -H "X-Content-SHA256: $(sha "$file")" \
            -D "$hdr" -o "$body" -w '%{http_code}' "$API/$path")" || code="000"
        case "$code" in
            200|201) rm -f "$body" "$hdr"; return 0 ;;
            429|5??|000)
                [ "$try" -lt "$DL_TRIES" ] || { echo "  ✗ $path: HTTP $code after $try tries" >&2; rm -f "$body" "$hdr"; return 1; }
                sleep "$(retry_wait "$hdr" "$try")"; try=$((try + 1)) ;;
            *)
                echo "  ✗ $path: HTTP $code $(head -c 300 "$body" 2>/dev/null | tr '\n' ' ')" >&2
                rm -f "$body" "$hdr"; return 1 ;;
        esac
    done
}

# have <public url> <file>: does dl.k5.dev already serve exactly <file> there?
# One HEAD (k2dl answers x-content-sha256 and etag with the sha256 it stored,
# and content-length). 0: x-content-sha256 and the etag are both the file's
# sha256 (any case; a weak W/ etag counts as none) and the length its size:
# nothing to send. 2: x-content-sha256 is there and another sha256, or all three
# are there and disagree: other bytes under this name (write-once: stop, nothing
# is sent or overwritten). 1: not there (404), or any of the three missing or
# unclear: send as before (the host checks the sha256 and refuses other bytes).
have() {
    local url="$1" file="$2" hdr code want size s e n
    hdr="$(mktemp "$WORK/head.XXXXXX")" || return 1
    dl_pace || { rm -f "$hdr"; return 1; }
    code="$(curl -sS -I --proto '=https' --proto-redir '=https' --max-redirs 10 --connect-timeout 20 \
        -D "$hdr" -o /dev/null -w '%{http_code}' "$url" 2>/dev/null)" || code="000"
    if [ "$code" != 200 ]; then rm -f "$hdr"; return 1; fi
    want="$(sha "$file" | tr 'A-F' 'a-f')"; size="$(wc -c <"$file" | tr -d ' ')"
    # One value per line (the last response's, after redirects): x-content-sha256, etag, content-length.
    awk '/^HTTP\//{s="";e="";n=""} {k=tolower($1); v=$2; gsub(/\r/,"",v)}
        k=="x-content-sha256:"{s=tolower(v)}
        k=="etag:"{e=v; if (e ~ /^[Ww]\//) e=""; gsub(/"/,"",e); e=tolower(e)}
        k=="content-length:"{n=v}
        END{print s; print e; print n}' "$hdr" >"$hdr.v"
    { IFS= read -r s; IFS= read -r e; IFS= read -r n; } <"$hdr.v"
    rm -f "$hdr" "$hdr.v"
    if [ "$s" = "$want" ] && [ "$e" = "$want" ] && [ "$n" = "$size" ]; then return 0; fi
    if [ -n "$s" ] && [ "$s" != "$want" ]; then return 2; fi
    if [ -n "$s" ] && [ -n "$e" ] && [ -n "$n" ]; then return 2; fi
    return 1
}

# dl_auth: the API base and the upload token's header file (0600).
dl_auth() {
    [ -n "${K5_DL_TOKEN_FILE:-}" ] && [ -s "$K5_DL_TOKEN_FILE" ] || die "K5_DL_TOKEN_FILE must name the file holding the $DL_FEED feed's upload token (the vault delivers it)"
    API="${K5_DL_API:-https://$DL_HOST/api/v1/feeds/$DL_FEED}"
    AUTH="$WORK/auth.hdr"
    (umask 077; printf 'Authorization: Bearer %s\n' "$(tr -d ' \r\n' <"$K5_DL_TOKEN_FILE")" >"$AUTH")
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
case "$cmd" in
    files|dl|github|complete|check-complete|local|beta|installer) ;;
    *) usage ;;
esac
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/k5-feed.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
brand

if [ "$cmd" = local ]; then
    [ $# -eq 2 ] || usage
    feed_copies "$1" "$WORK/feed" "$2"; check_local "$1" "$2" "$WORK/feed"
    echo "k5-feed: the files in $1 are K5 v$2's, every file the manifests name is there"
    exit 0
fi

VERSION="${1:-}"; [ -n "$VERSION" ] || usage; shift
VERSION="${VERSION#v}"
DIR=""; SIGS=""; DRY=0; COMMIT=""; ROLLBACK=0; FILES_ONLY=0
while [ $# -gt 0 ]; do
    case "$1" in
        --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
        --dir) [ $# -ge 2 ] || usage; DIR="$2"; shift 2 ;;
        --pointer-sigs) [ "$cmd" = dl ] && [ $# -ge 2 ] || usage; SIGS="$2"; shift 2 ;;
        --files-only) [ "$cmd" = dl ] || usage; FILES_ONLY=1; shift ;;
        --commit) [ "$cmd" = complete ] && [ $# -ge 2 ] || usage; COMMIT="$2"; shift 2 ;;
        --dry-run) DRY=1; shift ;;
        --rollback) [ "$cmd" = github ] || [ "$cmd" = beta ] || usage; ROLLBACK=1; shift ;;
        *) usage ;;
    esac
done
k2_is_release_repo "$REPO" || die "$REPO is not the release repo ($K2_RELEASE_REPO_NAMES)"
case "${K5_FEED_READBACK:-}" in
    ""|full|head) ;;
    *) die "K5_FEED_READBACK must be empty, full or head (got '${K5_FEED_READBACK}')" ;;
esac
if [ "$FILES_ONLY" = 1 ] && [ "${K5_FEED_READBACK:-}" = head ]; then
    die "--files-only always reads every file back in full: K5_FEED_READBACK=head is refused here"
fi
# A release candidate (x.y.z-rc.N, scripts/lib/rc-version.sh) never reaches
# K5's stable feeds, whatever the command: nothing is uploaded, moved or
# written. The beta feed (`beta`) is the one feed an rc moves.
if [ "$cmd" != beta ] && printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*$'; then
    die "$VERSION is a release candidate (a test release): dl.k5.dev, k5-feed and release-complete.json never carry one; it moves only the beta feed ($BETA_TAG): bash scripts/k5-feed.sh beta $VERSION"
fi
if [ "$cmd" = beta ]; then
    printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$' \
        || die "not a version: '$VERSION' (x.y.z or x.y.z-rc.N)"
fi
[ -n "$DIR" ] || DIR="$WORK/release"
# Deferred legs (the committed scripts/release-exceptions.tsv, Kessel
# Steward 12-09): a version whose Intel Mac app or Linux builds are still
# deferred never becomes what an install reads. Its manifests lack those
# platforms: an Intel K5 0.47.x shows an error on a latest.json without
# darwin-x86_64 (tauri-plugin-updater's TargetsNotFound), and a Linux
# daemon is told of a version with no build for it. So: dl uploads the
# versioned files only (write-once, not discoverable) and moves no pointer;
# github and complete refuse. Exit 5: held for the deferred legs.
DEFERRED="$(py "$ROOT/scripts/release-exceptions.py" shell "$VERSION" | sed -n "s/^K2RX_DEFERRED='\\(.*\\)'\$/\\1/p")" \
    || die "scripts/release-exceptions.tsv can't be read (above)"
deferred_hold() { # <what was not done>
    echo "k5-feed: held: v$VERSION has deferred legs ($DEFERRED, scripts/release-exceptions.tsv): $1. It moves once every leg is added and marked done." >&2
    exit 5
}
# Only the committed file decides (tracked, no assume-unchanged or
# skip-worktree bit, equal to HEAD): before anything uploads or moves.
case "$cmd" in
    dl|github|complete|beta|installer)
        py "$ROOT/scripts/release-exceptions.py" committed >/dev/null \
            || die "scripts/release-exceptions.tsv is not as committed (above): nothing was uploaded or moved" ;;
esac
case "$cmd" in
    installer) [ -z "$DEFERRED" ] || deferred_hold "$SERVER_INSTALLER was not changed" ;;
    github) [ -z "$DEFERRED" ] || deferred_hold "$FEED_TAG was not changed" ;;
    beta) [ -z "$DEFERRED" ] || deferred_hold "$BETA_TAG was not changed" ;;
    complete) [ -z "$DEFERRED" ] || deferred_hold "$MARKER was not written (the partner train starts on a release with every leg)" ;;
esac

case "$cmd" in
files)
    release_files "$VERSION" "$DIR"
    feed_copies "$DIR" "$WORK/feed" "$VERSION"; check_local "$DIR" "$VERSION" "$WORK/feed"
    (cd "$DIR" && ls -1 | LC_ALL=C sort)
    exit 0 ;;

github)
    mkdir -p "$WORK/rel" "$WORK/cur" "$WORK/back"
    rolling_back=0
    gh release download "v$VERSION" -R "$REPO" -p latest.json -p daemon-latest.json -D "$WORK/rel" --clobber \
        || die "couldn't read v$VERSION's manifests from $REPO"
    for f in $POINTERS; do
        got="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$WORK/rel/$f")" || die "$f is not JSON"
        [ "$got" = "$VERSION" ] || die "v$VERSION's $f names '$got'"
    done
    ver_ge "$VERSION" "$FIRST_K5" || die "$VERSION is a K2 version: the $FEED_TAG tag carries K5 releases only"
    feed_copies "$WORK/rel" "$WORK/feed" "$VERSION"
    if gh release view "$FEED_TAG" -R "$REPO" >/dev/null 2>&1; then
        if gh release download "$FEED_TAG" -R "$REPO" -p latest.json -D "$WORK/cur" --clobber 2>/dev/null; then
            now="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$WORK/cur/latest.json" 2>/dev/null || true)"
            if [ -n "$now" ] && [ "$now" != "$VERSION" ] && ver_ge "$now" "$VERSION"; then
                if [ "$ROLLBACK" -eq 0 ]; then
                    echo "k5-feed: $FEED_TAG already names v$now, newer than v$VERSION; nothing changed (pulling v$now? --rollback)"
                    exit 0
                fi
                echo "k5-feed: rolling $FEED_TAG back from v$now to v$VERSION (pull v$now on dl.k5.dev too: k2dl's pointer rollback)"
                rolling_back=1
            fi
        fi
        made=0
    else
        made=1
    fi
    # Release order: never ahead of K2's successor note. Only a real rollback
    # (the tag names a newer K5 now, so V was already live behind the note)
    # isn't held; --rollback on a first release, or with the tag on an older
    # or the same version, is held like any other run.
    if [ "$rolling_back" -eq 0 ] && ! note_live "$VERSION"; then
        echo "k5-feed: held: K2's successor note isn't live (above); $FEED_TAG was not changed. Publish the note, let its notBefore pass, then run github $VERSION again" >&2
        exit 4
    fi
    if [ "$DRY" -eq 1 ]; then
        echo "k5-feed: [dry] would put v$VERSION's $POINTERS on $FEED_TAG$([ "$made" -eq 1 ] && echo ' (made first: a prerelease, never Latest)')"
        exit 0
    fi
    if [ "$made" -eq 1 ]; then
        gh release create "$FEED_TAG" -R "$REPO" --prerelease --latest=false --title "K5 update feed (fallback)" \
            --notes "K5's update feed on GitHub: the newest K5 release's latest.json and daemon-latest.json. K5 reads these only when dl.k5.dev doesn't answer. Not a release to download." \
            || die "couldn't create the $FEED_TAG release on $REPO"
    fi
    gh release upload "$FEED_TAG" -R "$REPO" --clobber "$WORK/feed/latest.json" "$WORK/feed/daemon-latest.json" \
        || die "couldn't upload to $FEED_TAG"
    gh release download "$FEED_TAG" -R "$REPO" -p latest.json -p daemon-latest.json -D "$WORK/back" --clobber \
        || die "couldn't read $FEED_TAG back"
    for f in $POINTERS; do
        cmp -s "$WORK/feed/$f" "$WORK/back/$f" || die "$FEED_TAG/$f is not what was uploaded"
    done
    echo "k5-feed: $FEED_TAG now carries v$VERSION ($POINTERS), read back; K5's GitHub fallback reads it"
    exit 0 ;;

dl)
    if [ "$FILES_ONLY" = 1 ] && [ -n "$SIGS" ]; then die "--files-only moves no pointer: --pointer-sigs has nothing to do"; fi
    if [ "$FILES_ONLY" = 1 ]; then
        # No gh in this mode (its token may write): one that's called dies.
        gh() { die "--files-only uses no gh"; }
        unset GH_TOKEN GITHUB_TOKEN
        release_files_anon "$VERSION" "$DIR"
    else
        release_files "$VERSION" "$DIR"
    fi
    feed_copies "$DIR" "$WORK/feed" "$VERSION"; check_local "$DIR" "$VERSION" "$WORK/feed"
    if [ -n "$SIGS" ]; then
        # shellcheck source=scripts/lib/sign-updater.sh
        source "$HERE/lib/sign-updater.sh"
        for p in $POINTERS; do
            [ -f "$SIGS/$p.minisig" ] || die "--pointer-sigs: $SIGS/$p.minisig is missing"
            k2u_verify_u2 "$WORK/feed/$p" "$SIGS/$p.minisig" "$p" "$VERSION" >/dev/null \
                || die "$SIGS/$p.minisig is not the U2 signature of v$VERSION's $p (file:$p, version:$VERSION)"
        done
    fi
    files="$(cd "$DIR" && ls -1 | LC_ALL=C sort)"
    n="$(printf '%s\n' "$files" | grep -c .)"
    if [ "$DRY" -eq 1 ] && [ "$FILES_ONLY" = 1 ]; then
        echo "k5-feed: [dry] --files-only: would upload the $n files not already there to $DOWNLOADS/v$VERSION/ (write-once), read every one back, and touch no pointer"
        exit 0
    fi
    if [ "$DRY" -eq 1 ]; then
        [ -z "$DEFERRED" ] || deferred_hold "[dry] it would upload $n files to $DOWNLOADS/v$VERSION/ (write-once) and stop there; $POINTERS stay as they are"
        if note_live "$VERSION"; then
            echo "k5-feed: [dry] would upload $n files to $DOWNLOADS/v$VERSION/ (write-once), then $POINTERS${SIGS:+ (each .minisig first)}, and read every one back"
            exit 0
        fi
        echo "k5-feed: [dry] would upload $n files to $DOWNLOADS/v$VERSION/ (write-once) and stop there: K2's successor note isn't live (above), so $POINTERS stay as they are" >&2
        exit 4
    fi
    dl_auth
    DL_JOBS="${K5_DL_JOBS:-4}"
    case "$DL_JOBS" in ''|*[!0-9]*|0) die "K5_DL_JOBS must be a positive integer (got '$DL_JOBS')" ;; esac
    # --files-only sets it; one already set to 1 in the environment stays (fail-safe: no pointer then).
    if [ "$FILES_ONLY" = 1 ]; then K5_FEED_FILES_ONLY=1; else K5_FEED_FILES_ONLY="${K5_FEED_FILES_ONLY:-0}"; fi
    export WORK AUTH API DIR DOWNLOADS VERSION DL_HOST K5_FEED_FILES_ONLY
    export K5_DL_BACKOFF="${K5_DL_BACKOFF:-5}" K5_DL_PACE_MS="${K5_DL_PACE_MS:-700}" DL_TRIES
    case "$K5_DL_PACE_MS" in ''|*[!0-9]*) die "K5_DL_PACE_MS must be a whole number of milliseconds (got '$K5_DL_PACE_MS')" ;; esac
    case "$K5_DL_BACKOFF" in ''|*[!0-9]*) die "K5_DL_BACKOFF must be a whole number of seconds (got '$K5_DL_BACKOFF')" ;; esac
    export -f content_type sha put have fetch dl_pace retry_wait
    mkdir -p "$WORK/skipped"
    bad=0
    if ! printf '%s\n' "$files" | xargs -P "$DL_JOBS" -n 1 "${BASH:-bash}" -c '
        f="$1"
        st=0; have "$DOWNLOADS/v$VERSION/$f" "$DIR/$f" || st=$?
        case "$st" in
            0) echo "  = $f: already on $DL_HOST (same sha256 and size): not sent again" >&2; : >"$WORK/skipped/$f"; exit 0 ;;
            2) echo "  ✗ $f: $DL_HOST already holds other bytes under this name (write-once): nothing sent, nothing overwritten" >&2; exit 1 ;;
        esac
        put "download/v$VERSION/$f" "$DIR/$f"
    ' _; then
        bad=1
    fi
    [ "$bad" -eq 0 ] || die "v$VERSION's files are not all on $DL_HOST (above); the pointers were not moved"
    if [ "$FILES_ONLY" = 1 ]; then
        rm -f "$AUTH"
        mkdir -p "$WORK/back"
        if ! printf '%s\n' "$files" | xargs -P "$DL_JOBS" -n 1 "${BASH:-bash}" -c '
            f="$1"
            out="$(mktemp "$WORK/back/dl.XXXXXX")" || exit 1
            if fetch "$DOWNLOADS/v$VERSION/$f" "$out" && [ "$(sha "$out")" = "$(sha "$DIR/$f")" ]; then rm -f "$out"; exit 0; fi
            echo "  ✗ $DOWNLOADS/v$VERSION/$f is missing or not v$VERSION'\''s" >&2
            rm -f "$out"; exit 1
        ' _; then
            die "--files-only: the read-back over https://$DL_HOST failed (above); no pointer was touched"
        fi
        echo "k5-feed: --files-only: all $n files of v$VERSION are on $DL_HOST and read back byte for byte; no pointer was touched (latest.json, daemon-latest.json, beta, install-server)"
        exit 0
    fi
    if [ -n "$DEFERRED" ]; then
        rm -f "$AUTH"
        deferred_hold "its $n files are on $DL_HOST, and $POINTERS were not moved"
    fi
    # Release order: the pointers (what installs and the website follow) never
    # go ahead of K2's successor note.
    if ! note_live "$VERSION"; then
        rm -f "$AUTH"
        echo "k5-feed: held: v$VERSION's $n files are on $DL_HOST, but K2's successor note isn't live (above), so $POINTERS were not moved. Publish the note, let its notBefore pass, then run dl $VERSION again" >&2
        exit 4
    fi
    for p in $POINTERS; do
        if [ -n "$SIGS" ]; then
            put "$p.minisig" "$SIGS/$p.minisig" || die "$p.minisig was refused (above); $p was not moved"
        fi
        put "$p" "$WORK/feed/$p" || die "$p was refused (above)"
    done
    rm -f "$AUTH"
    echo "k5-feed: uploaded $n files and $POINTERS; reading every one back over https://$DL_HOST ..."
    # The read-back: every versioned file (bounded parallel), the pointers at
    # the brand's own feed URLs (what installs read), their signatures, and
    # any manifest URL not already verified in the versioned-file pass.
    mkdir -p "$WORK/back/ok" "$WORK/back/fail" "$WORK/back/head"
    export K5_FEED_READBACK="${K5_FEED_READBACK:-}"
    if ! printf '%s\n' "$files" | xargs -P "$DL_JOBS" -n 1 "${BASH:-bash}" -c '
        f="$1"
        # K5_FEED_READBACK=head: a file this run did not send (the HEAD check found
        # exactly its bytes there, read back in full by the run that sent it) is
        # read back by a HEAD again: x-content-sha256, etag and length must be its.
        if [ "$K5_FEED_READBACK" = head ] && [ -e "$WORK/skipped/$f" ]; then
            # 1 may be a busy host (429, 5xx, no answer): three tries.
            for i in 1 2 3; do
                st=0; have "$DOWNLOADS/v$VERSION/$f" "$DIR/$f" || st=$?
                [ "$st" = 1 ] && [ "$i" != 3 ] || break
                sleep "$K5_DL_BACKOFF"
            done
            if [ "$st" = 0 ]; then : > "$WORK/back/ok/$f"; : > "$WORK/back/head/$f"; echo "  ✓ $f: read back by HEAD (sha256 and length are its)" >&2; exit 0; fi
            echo "  ✗ $DOWNLOADS/v$VERSION/$f: its HEAD does not name its sha256 and length" >&2
            : > "$WORK/back/fail/$f"; exit 1
        fi
        out="$(mktemp "$WORK/back/dl.XXXXXX")" || exit 1
        if fetch "$DOWNLOADS/v$VERSION/$f" "$out" && [ "$(sha "$out")" = "$(sha "$DIR/$f")" ]; then
            : > "$WORK/back/ok/$f"
            rm -f "$out"
            exit 0
        fi
        echo "  ✗ $DOWNLOADS/v$VERSION/$f is missing or not v$VERSION'\''s" >&2
        : > "$WORK/back/fail/$f"
        rm -f "$out"
        exit 1
    ' _; then
        bad=1
    fi
    for pair in "latest.json $APP_FEED" "daemon-latest.json $DAEMON_FEED"; do
        p="${pair%% *}"; u="${pair#* }"
        if fetch "$u" "$WORK/back/p" && cmp -s "$WORK/back/p" "$WORK/feed/$p"; then
            echo "  ✓ $u is v$VERSION's $p"
        else
            echo "  ✗ $u is not v$VERSION's $p (installs read this URL)" >&2; bad=1
        fi
        if [ -n "$SIGS" ]; then
            if fetch "$u.minisig" "$WORK/back/s" && cmp -s "$WORK/back/s" "$SIGS/$p.minisig"; then :; else
                echo "  ✗ $u.minisig is not the signature uploaded" >&2; bad=1
            fi
        fi
    done
    while IFS= read -r u; do
        name="${u##*/}"
        if [ "$u" = "$DOWNLOADS/v$VERSION/$name" ]; then
            if [ -f "$WORK/back/ok/$name" ] && [ ! -f "$WORK/back/head/$name" ]; then
                continue
            fi
            if [ -f "$WORK/back/fail/$name" ]; then
                echo "  ✗ $u (named in the manifests) is missing or not v$VERSION's $name" >&2
                bad=1
                continue
            fi
        fi
        if fetch "$u" "$WORK/back/u" && [ "$(sha "$WORK/back/u")" = "$(sha "$DIR/$name")" ]; then
            [ ! -f "$WORK/back/head/$name" ] || : >"$WORK/back/full3-$name"
        else
            echo "  ✗ $u (named in the manifests) is missing or not v$VERSION's $name" >&2; bad=1
        fi
    done < <(py - "$WORK/feed" $POINTERS <<'PY'
import json, os, sys
d = sys.argv[1]
seen = set()
def urls(x):
    if isinstance(x, dict):
        for v in x.values(): yield from urls(v)
    elif isinstance(x, list):
        for v in x: yield from urls(v)
    elif isinstance(x, str) and x.startswith("https://"):
        yield x
for n in sys.argv[2:]:
    m = json.load(open(os.path.join(d, n)))
    m.pop("successor", None)
    for u in urls(m):
        if u not in seen:
            seen.add(u); print(u)
PY
)
    [ "$bad" -eq 0 ] || die "the read-back over https://$DL_HOST failed (above)"
    nh="$(find "$WORK/back/head" -type f | wc -l | tr -d ' ')"
    n3="$(find "$WORK/back" -maxdepth 1 -name 'full3-*' -type f | wc -l | tr -d ' ')"
    if [ "$nh" -gt 0 ]; then
        echo "k5-feed: $DL_HOST serves v$VERSION: $((n - nh + n3)) files read back in full over their public URLs, $((nh - n3)) checked by HEAD only (sha256 and length; read back in full by the run that sent them), $POINTERS read back in full"
    else
        echo "k5-feed: $DL_HOST serves v$VERSION: $n files and $POINTERS, every one read back over its public URL"
    fi
    exit 0 ;;

installer)
    printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "not a version: '$VERSION' (x.y.z)"
    url="https://$DL_HOST/$DL_FEED/$SERVER_INSTALLER"
    ver_ge "$VERSION" "$FIRST_SERVER_INSTALLER" || { echo "k5-feed: v$VERSION is from before the server installer ($FIRST_SERVER_INSTALLER); $url is not changed"; exit 0; }
    f="$WORK/$SERVER_INSTALLER"
    git -C "$ROOT" show "v$VERSION:$SERVER_INSTALLER_SRC" >"$f" 2>/dev/null && [ -s "$f" ] \
        || die "the tag v$VERSION (local) has no $SERVER_INSTALLER_SRC"
    bash -n "$f" || die "v$VERSION's $SERVER_INSTALLER_SRC doesn't parse (above)"
    printf '%s  %s\n' "$(sha "$f")" "$SERVER_INSTALLER" >"$f.sha256"
    if [ "$DRY" -eq 1 ]; then
        echo "k5-feed: [dry] would put v$VERSION's $SERVER_INSTALLER_SRC at $url ($(sha "$f")) and $url.sha256 beside it, once $DAEMON_FEED names v$VERSION, and read both back"
        exit 0
    fi
    fetch "$DAEMON_FEED" "$WORK/now.json" || die "can't read $DAEMON_FEED, so it can't be shown that v$VERSION is out: $url was not changed"
    now="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$WORK/now.json" 2>/dev/null || true)"
    [ "$now" = "$VERSION" ] || die "$DAEMON_FEED names '${now}', not v$VERSION: the installer goes up only with the release installs are on; $url was not changed"
    dl_auth
    for p in "$SERVER_INSTALLER" "$SERVER_INSTALLER.sha256"; do
        put "$p" "$WORK/$p" || { rm -f "$AUTH"; die "$p was refused (above). HTTP 400: the feed doesn't allow the name yet (ops, once: k2dl feed pointers add $DL_FEED $SERVER_INSTALLER,$SERVER_INSTALLER.sha256). Then run again: bash scripts/k5-feed.sh installer $VERSION"; }
    done
    rm -f "$AUTH"
    for p in "$SERVER_INSTALLER" "$SERVER_INSTALLER.sha256"; do
        fetch "https://$DL_HOST/$DL_FEED/$p" "$WORK/back" && cmp -s "$WORK/back" "$WORK/$p" || die "https://$DL_HOST/$DL_FEED/$p is not what was uploaded"
    done
    echo "k5-feed: $url is v$VERSION's server installer, with its sha256 beside it, both read back"
    exit 0 ;;

beta)
    # A K5 version (x.y.z or x.y.z-rc.N, checked above); the release's own
    # manifests, byte for byte (no feed_copies: an rc's files are only on GitHub).
    ver_ge "$VERSION" "$FIRST_K5" || die "$VERSION is a K2 version: the $BETA_TAG tag carries K5 releases only"
    mkdir -p "$WORK/rel" "$WORK/cur" "$WORK/back"
    gh release download "v$VERSION" -R "$REPO" -p latest.json -p daemon-latest.json -D "$WORK/rel" --clobber \
        || die "couldn't read v$VERSION's manifests from $REPO"
    for f in $POINTERS; do
        got="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$WORK/rel/$f")" || die "$f is not JSON"
        [ "$got" = "$VERSION" ] || die "v$VERSION's $f names '$got'"
    done
    made=1
    if gh release view "$BETA_TAG" -R "$REPO" >/dev/null 2>&1; then
        made=0
        if gh release download "$BETA_TAG" -R "$REPO" -p latest.json -p daemon-latest.json -D "$WORK/cur" --clobber 2>/dev/null; then
            now="$(py -c 'import json,sys; print(json.load(open(sys.argv[1])).get("version",""))' "$WORK/cur/latest.json" 2>/dev/null || true)"
            case "$(rc_cmp "${now:-none}" "$VERSION")" in
                gt)
                    if [ "$ROLLBACK" -eq 0 ]; then
                        echo "k5-feed: $BETA_TAG already names v$now, newer than v$VERSION; nothing changed (pulling v$now? --rollback)"
                        exit 0
                    fi
                    echo "k5-feed: rolling $BETA_TAG back from v$now to v$VERSION" ;;
                eq)
                    if cmp -s "$WORK/cur/latest.json" "$WORK/rel/latest.json" && [ -f "$WORK/cur/daemon-latest.json" ] \
                        && cmp -s "$WORK/cur/daemon-latest.json" "$WORK/rel/daemon-latest.json"; then
                        echo "k5-feed: $BETA_TAG already carries v$VERSION ($POINTERS, the same bytes); nothing changed"
                        exit 0
                    fi
                    echo "k5-feed: $BETA_TAG names v$VERSION but not its exact files; putting them up again" ;;
                lt) ;;
                *)
                    [ "$ROLLBACK" -eq 1 ] || die "$BETA_TAG's latest.json names '${now}', not a version this script can order; nothing changed (to replace it anyway: beta $VERSION --rollback)"
                    echo "k5-feed: replacing $BETA_TAG's unreadable latest.json ('${now}') with v$VERSION's (--rollback)" ;;
            esac
        fi
    fi
    if [ "$DRY" -eq 1 ]; then
        echo "k5-feed: [dry] would put v$VERSION's own $POINTERS on $BETA_TAG$([ "$made" -eq 1 ] && echo ' (made first: a prerelease, never Latest)')"
        exit 0
    fi
    if [ "$made" -eq 1 ]; then
        gh release create "$BETA_TAG" -R "$REPO" --prerelease --latest=false --title "K5 beta update feed" \
            --notes "K5's beta (test release) update feed: the newest release candidate's or release's latest.json and daemon-latest.json. K5 installs with Get beta updates on read these. Not a release to download." \
            || die "couldn't create the $BETA_TAG release on $REPO"
    fi
    gh release upload "$BETA_TAG" -R "$REPO" --clobber "$WORK/rel/latest.json" "$WORK/rel/daemon-latest.json" \
        || die "couldn't upload to $BETA_TAG"
    gh release download "$BETA_TAG" -R "$REPO" -p latest.json -p daemon-latest.json -D "$WORK/back" --clobber \
        || die "couldn't read $BETA_TAG back"
    for f in $POINTERS; do
        cmp -s "$WORK/rel/$f" "$WORK/back/$f" || die "$BETA_TAG/$f is not what was uploaded"
    done
    echo "k5-feed: $BETA_TAG now carries v$VERSION ($POINTERS), read back; K5 installs with beta updates on read it"
    exit 0 ;;

complete)
    printf '%s\n' "$COMMIT" | grep -Eq '^[0-9a-f]{40}$' || die "complete needs --commit <the 40-hex release commit>"
    tagc="$(git -C "$ROOT" rev-parse "v$VERSION^{commit}" 2>/dev/null)" || die "no local tag v$VERSION to check the commit against"
    [ "$tagc" = "$COMMIT" ] || die "tag v$VERSION is $tagc, not $COMMIT"
    mkdir -p "$DIR"
    gh release download "v$VERSION" -R "$REPO" -p 'SHA256SUMS*' -D "$DIR" --clobber >/dev/null \
        || die "v$VERSION has no SHA256SUMS file to name"
    py - "$DIR" "$VERSION" "$COMMIT" "$BRAND_ID" "$WORK/$MARKER" <<'PY' || die "couldn't write $MARKER"
import glob, hashlib, json, os, sys, time
d, version, commit, brand, out = sys.argv[1:]
sums = sorted(glob.glob(os.path.join(d, "SHA256SUMS*")))
if not sums:
    sys.exit("no SHA256SUMS file")
doc = {
    "schema": "k5-release-complete/1",
    "brand": brand,
    "version": version,
    "tag": "v" + version,
    "commit": commit,
    "sha256sums": [{"asset": os.path.basename(p), "sha256": hashlib.sha256(open(p, "rb").read()).hexdigest()} for p in sums],
    "completed_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
}
with open(out, "w") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
    f.write("\n")
PY
    if [ "$DRY" -eq 1 ]; then
        cp "$WORK/$MARKER" "$DIR/$MARKER"
        echo "k5-feed: [dry] $DIR/$MARKER written; would upload it to v$VERSION as its last file"
        exit 0
    fi
    gh release upload "v$VERSION" -R "$REPO" --clobber "$WORK/$MARKER" || die "couldn't upload $MARKER to v$VERSION"
    mkdir -p "$WORK/back"
    gh release download "v$VERSION" -R "$REPO" -p "$MARKER" -D "$WORK/back" --clobber || die "couldn't read $MARKER back"
    cmp -s "$WORK/$MARKER" "$WORK/back/$MARKER" || die "v$VERSION/$MARKER is not what was uploaded"
    echo "k5-feed: v$VERSION/$MARKER is up (commit ${COMMIT:0:12}); the partner train may start"
    exit 0 ;;

check-complete)
    mkdir -p "$DIR"
    gh release download "v$VERSION" -R "$REPO" -p "$MARKER" -p 'SHA256SUMS*' -D "$DIR" --clobber >/dev/null \
        || die "v$VERSION has no $MARKER yet: the release isn't complete"
    [ -f "$DIR/$MARKER" ] || die "v$VERSION has no $MARKER yet: the release isn't complete"
    py - "$DIR" "$VERSION" "$MARKER" <<'PY' || die "v$VERSION's $MARKER does not match the release (above)"
import hashlib, json, os, re, sys
d, version, marker = sys.argv[1:]
m = json.load(open(os.path.join(d, marker)))
errs = []
if m.get("schema") != "k5-release-complete/1": errs.append("schema %r" % m.get("schema"))
if m.get("version") != version or m.get("tag") != "v" + version: errs.append("names %s / %s" % (m.get("version"), m.get("tag")))
if not re.fullmatch(r"[0-9a-f]{40}", str(m.get("commit"))): errs.append("no commit")
listed = {e["asset"]: e["sha256"] for e in m.get("sha256sums", [])}
there = {f for f in os.listdir(d) if f.startswith("SHA256SUMS")}
if not listed: errs.append("names no SHA256SUMS file")
if set(listed) != there: errs.append("names %s, the release has %s" % (sorted(listed), sorted(there)))
for a, s in listed.items():
    p = os.path.join(d, a)
    if os.path.isfile(p) and hashlib.sha256(open(p, "rb").read()).hexdigest() != s:
        errs.append("%s changed since the marker" % a)
for e in errs: print("  " + e, file=sys.stderr)
if errs: sys.exit(1)
print("%s %s" % (m["tag"], m["commit"]))
PY
    exit 0 ;;
esac
